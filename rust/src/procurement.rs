//! Procurement recommendations: build, simulate, approve, receive, cancel, export.
use crate::auth::sensitive;
use crate::export::*;
use crate::pred::forecast_for;
use crate::util::*;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::Json;
use chrono::Duration;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub fn status_label(status: &str) -> &str {
    match status {
        "draft" => "Draf",
        "approved" => "Disetujui",
        "partially_received" => "Diterima sebagian",
        "received" => "Diterima lengkap",
        "cancelled" => "Dibatalkan",
        other => other,
    }
}

fn urgency(current: i64, min_stock: i64, net: f64, avg_week: f64) -> &'static str {
    if net <= 0.0 && current >= min_stock && avg_week <= 0.0 { return "rendah"; }
    if (current as f64) <= min_stock as f64 * 0.5 || (current < min_stock && net > 0.0) { return "kritis"; }
    if current < min_stock || net >= avg_week * 2.0 { return "tinggi"; }
    if net > 0.0 { return "sedang"; }
    "rendah"
}

pub struct LinePlan {
    pub safety_stock: i64,
    pub lead_time_need: i64,
    pub net_need: f64,
    pub recommended_qty: i64,
    pub urgency: &'static str,
}

pub fn line_plan(predicted: f64, current: i64, min_stock: i64, period_weeks: i64, safety_days: i64, lead_days: i64, rounding: i64) -> LinePlan {
    let weeks = period_weeks.max(1) as f64;
    let rounding = rounding.max(1);
    let avg_week = predicted / weeks;
    let safety = (avg_week * safety_days as f64 / 7.0).ceil() as i64;
    let lead = (avg_week * lead_days as f64 / 7.0).ceil() as i64;
    let min_gap = (min_stock - current).max(0);
    let net = (predicted + safety as f64 + lead as f64 - current as f64).max(0.0);
    let recommended = ((net.max(min_gap as f64)) / rounding as f64).ceil() as i64 * rounding;
    LinePlan { safety_stock: safety, lead_time_need: lead, net_need: net, recommended_qty: recommended, urgency: urgency(current, min_stock, net, avg_week) }
}

fn fmt_dot(v: f64, decimals: i32) -> String {
    let s = format!("{:.*}", decimals.max(0) as usize, v);
    let (int_part, frac) = match s.split_once('.') { Some((a, b)) => (a.to_string(), Some(b.to_string())), None => (s, None) };
    let (sign, digits) = if let Some(rest) = int_part.strip_prefix('-') { ("-", rest.to_string()) } else { ("", int_part) };
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push('.'); }
        out.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{out},{f}"),
        None => format!("{sign}{out}"),
    }
}

fn fmt_dot0(v: f64) -> String { fmt_dot(v, 0) }

pub struct MedRow {
    pub id: i64,
    pub name: String,
    pub code: String,
    pub unit: String,
    pub min_stock: i64,
    pub cost_price: f64,
    pub is_demo: bool,
}

fn load_medicines(conn: &Connection) -> Vec<MedRow> {
    let mut stmt = match conn.prepare("SELECT id, name, code, COALESCE(unit,'Strip'), COALESCE(min_stock,0), COALESCE(cost_price,0), COALESCE(is_demo,0) FROM medicines WHERE COALESCE(is_active,1) = 1 ORDER BY name") {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    stmt.query_map([], |r| Ok(MedRow {
        id: r.get(0)?, name: r.get(1)?, code: r.get(2)?, unit: r.get(3)?, min_stock: r.get(4)?, cost_price: r.get(5)?, is_demo: r.get::<_, Option<bool>>(6)?.unwrap_or(false),
    })).map(|it| it.flatten().collect()).unwrap_or_default()
}

fn stock_of(conn: &Connection, medicine_id: i64) -> i64 {
    conn.query_row("SELECT COALESCE(physical_stock,0) FROM inventory WHERE medicine_id = ?1", params![medicine_id], |r| r.get(0)).optional().ok().flatten().unwrap_or(0)
}

pub fn build_items(conn: &Connection, period_weeks: i64, config: &Value) -> Result<Vec<Value>, String> {
    let safety_days = as_i64(config, "safety_stock_days", 14);
    let lead_days = as_i64(config, "lead_time_days", 7);
    let rounding = as_i64(config, "rounding_unit", 1).max(1);
    let source = config.get("forecast_source").and_then(|v| v.as_str()).unwrap_or("weekly");
    let medicines = load_medicines(conn);
    let mut rows: Vec<Value> = Vec::new();
    for med in &medicines {
        if source != "weekly" && med.is_demo { continue; }
        let (predicted, forecast_start) = if source == "weekly" {
            let (pred, run_id) = forecast_for(conn, med.id, period_weeks);
            let run = match run_id { Some(r) => r, None => continue };
            let start: Option<String> = conn.query_row("SELECT start_date FROM prediction_runs WHERE id = ?1", params![run], |r| r.get(0)).optional().ok().flatten();
            let start = match start.as_deref().and_then(parse_date) { Some(d) => d, None => continue };
            (pred, start)
        } else {
            let (pred, run_id) = forecast_for(conn, med.id, period_weeks);
            if run_id.is_none() { continue; }
            let start: Option<String> = conn.query_row("SELECT start_date FROM prediction_runs WHERE id = ?1", params![run_id.unwrap()], |r| r.get(0)).optional().ok().flatten();
            match start.as_deref().and_then(parse_date) { Some(d) => (pred, d), None => continue }
        };
        let current = stock_of(conn, med.id);
        let forecast_end = forecast_start + Duration::days(7 * period_weeks.max(1) - 1);
        let plan = line_plan(predicted, current, med.min_stock, period_weeks, safety_days, lead_days, rounding);
        let mut reason = format!(
            "Prakiraan {} pekan {} {}; stok fisik {}; stok pengaman {}; kebutuhan waktu tunggu {}; minimum stok {}.",
            period_weeks, fmt_dot0(predicted), med.unit, fmt_dot0(current as f64), fmt_dot0(plan.safety_stock as f64), fmt_dot0(plan.lead_time_need as f64), fmt_dot0(med.min_stock as f64)
        );
        let unit_price = med.cost_price.max(0.0);
        if med.cost_price <= 0.0 {
            reason.push_str(" Harga beli belum diisi. Biaya item ini belum dihitung.");
        }
        rows.push(json!({
            "medicine_id": med.id, "name": med.name, "code": med.code, "unit": med.unit,
            "current_stock": current, "predicted_demand": py_round(predicted, 2), "predicted_raw": predicted,
            "safety_stock": plan.safety_stock, "lead_time_need": plan.lead_time_need, "min_stock": med.min_stock,
            "recommended_qty": plan.recommended_qty, "final_qty": plan.recommended_qty, "unit_price": unit_price,
            "urgency": plan.urgency, "reason": reason,
            "forecast_start": forecast_start.format("%Y-%m-%d").to_string(), "forecast_end": forecast_end.format("%Y-%m-%d").to_string(),
        }));
    }
    let rank = |u: &str| match u { "kritis" => 0, "tinggi" => 1, "sedang" => 2, _ => 3 };
    rows.sort_by(|a, b| {
        let ra = rank(a["urgency"].as_str().unwrap_or("rendah"));
        let rb = rank(b["urgency"].as_str().unwrap_or("rendah"));
        ra.cmp(&rb).then_with(|| b["predicted_demand"].as_f64().unwrap_or(0.0).partial_cmp(&a["predicted_demand"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
    });
    Ok(rows)
}

pub fn simulate(conn: &Connection, period_weeks_in: Option<i64>, overrides: &Value) -> Result<Value, String> {
    let config = get_procurement_config(conn);
    let active = json!({
        "lead_time_days": as_i64(&config, "lead_time_days", 7),
        "safety_stock_days": as_i64(&config, "safety_stock_days", 14),
        "rounding_unit": as_i64(&config, "rounding_unit", 1).max(1),
    });
    let pick = |key: &str| overrides.get(key).and_then(|v| v.as_i64()).unwrap_or_else(|| active[key].as_i64().unwrap_or(0));
    let scenario = json!({"lead_time_days": pick("lead_time_days"), "safety_stock_days": pick("safety_stock_days"), "rounding_unit": pick("rounding_unit").max(1)});
    let weeks = period_weeks_in.unwrap_or_else(|| as_i64(&config, "default_horizon_weeks", 4));
    let mut cfg = config.clone();
    if let Some(obj) = cfg.as_object_mut() {
        obj.insert("forecast_source".into(), overrides.get("forecast_source").cloned().unwrap_or(json!("weekly")));
    }
    let source = cfg["forecast_source"].as_str().unwrap_or("weekly").to_string();
    let rows = build_items(conn, weeks, &cfg)?;
    if rows.is_empty() {
        if source != "weekly" { return Err("Periksa kecocokan kode dan ketersediaan saldo stok.".into()); }
        return Err("Belum ada prakiraan lengkap untuk periode ini. Jalankan analisis dengan horizon yang sesuai.".into());
    }
    let mut items = Vec::new();
    let (mut base_units, mut sim_units): (i64, i64) = (0, 0);
    let (mut base_cost, mut sim_cost): (f64, f64) = (0.0, 0.0);
    let (mut increased, mut decreased, mut changed) = (0i64, 0i64, 0i64);
    let mut starts: Vec<String> = Vec::new();
    let mut ends: Vec<String> = Vec::new();
    for row in &rows {
        let predicted_raw = row["predicted_raw"].as_f64().unwrap_or(0.0);
        let current = row["current_stock"].as_i64().unwrap_or(0);
        let min_stock = row["min_stock"].as_i64().unwrap_or(0);
        let plan = line_plan(predicted_raw, current, min_stock, weeks, as_i64(&scenario, "safety_stock_days", 14), as_i64(&scenario, "lead_time_days", 7), as_i64(&scenario, "rounding_unit", 1));
        let base_qty = row["recommended_qty"].as_i64().unwrap_or(0);
        let sim_qty = plan.recommended_qty;
        let price = row["unit_price"].as_f64().unwrap_or(0.0);
        let base_sub = py_round(base_qty as f64 * price, 2);
        let sim_sub = py_round(sim_qty as f64 * price, 2);
        let delta_qty = sim_qty - base_qty;
        let delta_cost = py_round(sim_sub - base_sub, 2);
        base_units += base_qty; sim_units += sim_qty;
        base_cost += base_qty as f64 * price; sim_cost += sim_qty as f64 * price;
        if delta_qty > 0 { increased += 1; } else if delta_qty < 0 { decreased += 1; }
        if delta_qty != 0 { changed += 1; }
        if let Some(s) = row["forecast_start"].as_str() { starts.push(s.to_string()); }
        if let Some(e) = row["forecast_end"].as_str() { ends.push(e.to_string()); }
        items.push(json!({
            "medicine_id": row["medicine_id"], "name": row["name"], "code": row["code"], "unit": row["unit"],
            "current_stock": current, "min_stock": min_stock, "predicted_demand": row["predicted_demand"], "unit_price": price,
            "baseline": {
                "safety_stock": row["safety_stock"], "lead_time_need": row["lead_time_need"],
                "recommended_qty": base_qty, "urgency": row["urgency"], "subtotal": base_sub,
            },
            "simulated": {
                "safety_stock": plan.safety_stock, "lead_time_need": plan.lead_time_need,
                "recommended_qty": sim_qty, "urgency": plan.urgency, "subtotal": sim_sub,
            },
            "delta_qty": delta_qty, "delta_cost": delta_cost, "changed": delta_qty != 0,
            "safety_changed": plan.safety_stock != row["safety_stock"].as_i64().unwrap_or(0) || plan.lead_time_need != row["lead_time_need"].as_i64().unwrap_or(0),
            "urgency_changed": plan.urgency != row["urgency"].as_str().unwrap_or(""),
        }));
    }
    let baseline_cost = py_round(base_cost, 2);
    let simulated_cost = py_round(sim_cost, 2);
    let delta_cost = py_round(simulated_cost - baseline_cost, 2);
    let missing_costs = rows.iter().filter(|r| r["unit_price"].as_f64().unwrap_or(0.0) <= 0.0).count();
    let unique_starts: HashSet<&String> = starts.iter().collect();
    Ok(json!({
        "period_weeks": weeks, "active": active, "scenario": scenario,
        "forecast_label": cfg.get("forecast_label").and_then(|v| v.as_str()).unwrap_or("Prediksi mingguan"),
        "unverified_inventory": cfg.get("unverified_inventory").and_then(|v| v.as_i64()).unwrap_or(0),
        "missing_forecasts": cfg.get("missing_forecasts").and_then(|v| v.as_i64()).unwrap_or(0),
        "missing_costs": missing_costs,
        "changed": scenario != active,
        "forecast_start": starts.iter().min(),
        "forecast_end": ends.iter().max(),
        "mixed_periods": unique_starts.len() > 1,
        "baseline": {"total_items": items.len(), "total_units": base_units, "total_estimated_cost": baseline_cost},
        "simulated": {"total_items": items.len(), "total_units": sim_units, "total_estimated_cost": simulated_cost},
        "delta": {
            "total_units": sim_units - base_units, "total_estimated_cost": delta_cost,
            "cost_percent": if baseline_cost != 0.0 { Some(py_round(delta_cost / baseline_cost * 100.0, 1)) } else { None },
            "changed_items": changed, "increased_items": increased, "decreased_items": decreased,
        },
        "items": items,
    }))
}

pub fn receipt_totals(conn: &Connection, rec_id: i64) -> (i64, i64, i64, i64, String) {
    let mut stmt = match conn.prepare("SELECT final_qty, COALESCE(received_qty,0) FROM procurement_items WHERE recommendation_id = ?1") {
        Ok(s) => s,
        Err(_) => return (0, 0, 0, 0, "none".into()),
    };
    let rows: Vec<(i64, i64)> = stmt.query_map(params![rec_id], |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or(0), r.get::<_, Option<i64>>(1)?.unwrap_or(0)))).map(|it| it.flatten().collect()).unwrap_or_default();
    let (mut units, mut received, mut remaining, mut completed) = (0i64, 0i64, 0i64, 0i64);
    for (fq, rq) in rows {
        let rem = (fq - rq).max(0);
        units += fq; received += rq; remaining += rem;
        if fq > 0 && rem == 0 { completed += 1; }
    }
    let status = if units > 0 && remaining == 0 { "complete" } else if received > 0 { "partial" } else { "none" };
    (units, received, remaining, completed, status.to_string())
}

pub fn serialize(conn: &Connection, rec_id: i64, detail: bool) -> Option<Value> {
    let row = conn.query_row(
        "SELECT id, code, COALESCE(period_weeks,4), COALESCE(status,'draft'), COALESCE(total_estimated_cost,0), created_at, updated_at,
                notes, assumptions_json, received_at, received_by FROM procurement_recommendations WHERE id = ?1",
        params![rec_id],
        |r| Ok((
            r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, f64>(4)?,
            r.get::<_, Option<String>>(5)?, r.get::<_, Option<String>>(6)?, r.get::<_, Option<String>>(7)?,
            r.get::<_, Option<String>>(8)?, r.get::<_, Option<String>>(9)?, r.get::<_, Option<i64>>(10)?,
        )),
    ).optional().ok().flatten()?;
    let (id, code, period_weeks, status, total_cost, created_at, updated_at, notes, assumptions_raw, received_at, received_by) = row;
    let assumptions: Value = assumptions_raw.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| json!({}));
    let totals = receipt_totals(conn, id);
    let received_by_name: Option<String> = received_by.and_then(|uid| conn.query_row("SELECT full_name FROM users WHERE id = ?1", params![uid], |r| r.get::<_, String>(0)).optional().ok().flatten());
    let receipt_count: i64 = conn.query_row("SELECT COUNT(*) FROM procurement_receipts WHERE recommendation_id = ?1", params![id], |r| r.get(0)).unwrap_or(0);
    let total_items: i64 = conn.query_row("SELECT COUNT(*) FROM procurement_items WHERE recommendation_id = ?1", params![id], |r| r.get(0)).unwrap_or(0);
    let mut items: Vec<Value> = Vec::new();
    let mut receipts: Vec<Value> = Vec::new();
    if detail {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT i.id, i.medicine_id, COALESCE(m.name,''), COALESCE(m.code,''), COALESCE(m.unit,''), COALESCE(m.category,''),
                    COALESCE(i.current_stock,0), COALESCE(i.predicted_demand,0), COALESCE(i.safety_stock,0), COALESCE(i.min_stock,0),
                    COALESCE(i.recommended_qty,0), COALESCE(i.final_qty,0), COALESCE(i.received_qty,0), COALESCE(i.unit_price,0),
                    COALESCE(i.urgency,'rendah'), i.reason, i.adjustment_reason
             FROM procurement_items i LEFT JOIN medicines m ON m.id = i.medicine_id WHERE i.recommendation_id = ?1 ORDER BY i.id",
        ) {
            if let Ok(rows) = stmt.query_map(params![id], |r| Ok((
                r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?, r.get::<_, f64>(7)?, r.get::<_, i64>(8)?, r.get::<_, i64>(9)?, r.get::<_, i64>(10)?, r.get::<_, i64>(11)?,
                r.get::<_, i64>(12)?, r.get::<_, f64>(13)?, r.get::<_, String>(14)?, r.get::<_, Option<String>>(15)?, r.get::<_, Option<String>>(16)?,
            ))) {
                for (iid, mid, name, mcode, unit, category, current, predicted, safety, min_stock, rec_qty, final_qty, received_qty, price, urgency, reason, adj) in rows.flatten() {
                    let remaining = (final_qty - received_qty).max(0);
                    items.push(json!({
                        "id": iid, "medicine_id": mid, "name": name, "code": mcode, "unit": unit, "category": category,
                        "current_stock": current, "predicted_demand": predicted, "safety_stock": safety, "min_stock": min_stock,
                        "recommended_qty": rec_qty, "final_qty": final_qty, "received_qty": received_qty, "remaining_qty": remaining,
                        "receipt_complete": remaining == 0, "unit_price": price, "subtotal": py_round(final_qty as f64 * price, 2),
                        "urgency": urgency, "reason": reason, "adjustment_reason": adj,
                    }));
                }
            }
        }
        if let Ok(mut stmt) = conn.prepare(
            "SELECT r.id, r.code, r.received_at, r.received_by, COALESCE(u.full_name,'Sistem'), r.note, COALESCE(r.total_quantity,0)
             FROM procurement_receipts r LEFT JOIN users u ON u.id = r.received_by WHERE r.recommendation_id = ?1
             ORDER BY r.received_at DESC, r.id DESC",
        ) {
            if let Ok(rows) = stmt.query_map(params![id], |r| Ok((
                r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, i64>(6)?,
            ))) {
                for (rid, rcode, rat, rby, rbyname, rnote, rqty) in rows.flatten() {
                    let mut lines: Vec<Value> = Vec::new();
                    if let Ok(mut ls) = conn.prepare(
                        "SELECT li.id, li.item_id, li.medicine_id, COALESCE(m.name,''), COALESCE(m.code,''), COALESCE(m.unit,''), li.quantity, COALESCE(li.stock_before,0), COALESCE(li.stock_after,0)
                         FROM procurement_receipt_items li LEFT JOIN medicines m ON m.id = li.medicine_id WHERE li.receipt_id = ?1 ORDER BY li.id",
                    ) {
                        if let Ok(lrows) = ls.query_map(params![rid], |r| Ok((
                            r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?,
                            r.get::<_, i64>(6)?, r.get::<_, i64>(7)?, r.get::<_, i64>(8)?,
                        ))) {
                            for (lid, item_id, med_id, name, mcode, unit, qty, before, after) in lrows.flatten() {
                                lines.push(json!({"id": lid, "item_id": item_id, "medicine_id": med_id, "name": name, "code": mcode, "unit": unit, "quantity": qty, "stock_before": before, "stock_after": after}));
                            }
                        }
                    }
                    receipts.push(json!({
                        "id": rid, "code": rcode, "received_at": rat.as_deref().map(iso_from_db), "received_by": rby,
                        "received_by_name": rbyname, "note": rnote, "total_quantity": rqty, "items": lines,
                    }));
                }
            }
        }
    }
    let can_receive = (status == "approved" || status == "partially_received") && totals.2 > 0;
    Some(json!({
        "id": id, "code": code, "period_weeks": period_weeks, "status": status, "status_label": status_label(&status),
        "total_estimated_cost": total_cost,
        "created_at": created_at.as_deref().map(iso_from_db),
        "updated_at": updated_at.as_deref().map(iso_from_db),
        "notes": notes, "assumptions": assumptions,
        "forecast_start": assumptions.get("forecast_start"), "forecast_end": assumptions.get("forecast_end"),
        "received_at": received_at.as_deref().map(iso_from_db), "received_by": received_by, "received_by_name": received_by_name,
        "total_received_qty": totals.1, "total_remaining_qty": totals.2, "completed_items": totals.3, "receipt_status": totals.4,
        "can_receive": can_receive, "receipt_count": receipt_count, "receipts": receipts, "items": items,
        "total_items": total_items, "total_units": totals.0,
    }))
}

pub fn latest_id(conn: &Connection) -> Option<i64> {
    conn.query_row("SELECT id FROM procurement_recommendations ORDER BY created_at DESC, id DESC LIMIT 1", [], |r| r.get(0)).optional().ok().flatten()
}

pub fn create_recommendation(conn: &Connection, period_weeks: i64, user_id: Option<i64>, notes: Option<String>, forecast_source: &str) -> Result<i64, String> {
    let mut config = get_procurement_config(conn);
    if let Some(obj) = config.as_object_mut() { obj.insert("forecast_source".into(), json!(forecast_source)); }
    let items = build_items(conn, period_weeks, &config)?;
    if items.is_empty() {
        if forecast_source != "weekly" { return Err("Tidak ada produk dengan prakiraan dan saldo stok tercatat. Periksa inventaris.".into()); }
        return Err("Belum ada prakiraan lengkap untuk periode ini. Jalankan analisis dengan horizon yang sesuai.".into());
    }
    let prefix = format!("PRC-{}", today().format("%Y%m%d"));
    let count_today: i64 = conn.query_row("SELECT COUNT(*) FROM procurement_recommendations WHERE code LIKE ?1", params![format!("{prefix}-%")], |r| r.get(0)).unwrap_or(0);
    let code = format!("{prefix}-{:03}", count_today + 1);
    let mut assumptions = config.as_object().cloned().unwrap_or_default();
    if forecast_source == "weekly" {
        let active_count: i64 = conn.query_row("SELECT COUNT(*) FROM medicines WHERE COALESCE(is_active,1) = 1", [], |r| r.get(0)).unwrap_or(0);
        assumptions.insert("missing_forecasts".into(), json!((active_count - items.len() as i64).max(0)));
    }
    let missing_costs = items.iter().filter(|r| r["unit_price"].as_f64().unwrap_or(0.0) <= 0.0).count();
    assumptions.insert("missing_costs".into(), json!(missing_costs));
    let starts: Vec<String> = items.iter().filter_map(|r| r.get("forecast_start").and_then(|v| v.as_str()).map(|s| s.to_string())).collect();
    let ends: Vec<String> = items.iter().filter_map(|r| r.get("forecast_end").and_then(|v| v.as_str()).map(|s| s.to_string())).collect();
    let uniq: HashSet<&String> = starts.iter().collect();
    assumptions.insert("mixed_periods".into(), json!(uniq.len() > 1));
    if let Some(s) = starts.iter().min() { assumptions.insert("forecast_start".into(), json!(s)); }
    if let Some(e) = ends.iter().max() { assumptions.insert("forecast_end".into(), json!(e)); }
    let now = db_now();
    let assumptions_json = Value::Object(assumptions).to_string();
    let _ = conn.execute_batch("BEGIN IMMEDIATE");
    let result = (|| -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO procurement_recommendations (code, period_weeks, status, total_estimated_cost, assumptions_json, notes, created_by, created_at, updated_at)
             VALUES (?1, ?2, 'draft', 0, ?3, ?4, ?5, ?6, ?6)",
            params![code, period_weeks, assumptions_json, notes, user_id, now],
        )?;
        let rec_id = conn.last_insert_rowid();
        let mut total = 0.0;
        for row in &items {
            let final_qty = row["final_qty"].as_i64().unwrap_or(0);
            let price = row["unit_price"].as_f64().unwrap_or(0.0);
            conn.execute(
                "INSERT INTO procurement_items (recommendation_id, medicine_id, current_stock, predicted_demand, safety_stock, min_stock, recommended_qty, final_qty, unit_price, urgency, reason)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![rec_id, row["medicine_id"].as_i64().unwrap_or(0), row["current_stock"].as_i64().unwrap_or(0), row["predicted_demand"].as_f64().unwrap_or(0.0), row["safety_stock"].as_i64().unwrap_or(0), row["min_stock"].as_i64().unwrap_or(0), row["recommended_qty"].as_i64().unwrap_or(0), final_qty, price, row["urgency"].as_str().unwrap_or("rendah"), row["reason"].as_str().unwrap_or("")],
            )?;
            total += final_qty as f64 * price;
        }
        conn.execute("UPDATE procurement_recommendations SET total_estimated_cost = ?1 WHERE id = ?2", params![py_round(total, 2), rec_id])?;
        Ok(rec_id)
    })();
    let rec_id = match result {
        Ok(id) => id,
        Err(e) => { let _ = conn.execute_batch("ROLLBACK"); return Err(e.to_string()); }
    };
    log_activity(conn, user_id, "procurement", &format!("Rekomendasi pengadaan {code} dibuat."), Some("procurement"), Some(rec_id));
    notify(conn, "procurement", "Rekomendasi baru", &format!("{code} berisi {} usulan pembelian.", items.len()), "info", None);
    let _ = conn.execute_batch("COMMIT");
    Ok(rec_id)
}

// ------------------------- Handlers -------------------------

pub async fn list_recommendations(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let ids: Vec<i64> = conn.prepare("SELECT id FROM procurement_recommendations ORDER BY created_at DESC LIMIT 30").ok()
        .and_then(|mut s| s.query_map([], |r| r.get::<_, i64>(0)).ok().map(|it| it.flatten().collect())).unwrap_or_default();
    let out: Vec<Value> = ids.into_iter().filter_map(|id| serialize(&conn, id, false)).collect();
    Ok(Json(json!(out)))
}

pub async fn latest(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    match latest_id(&conn).and_then(|id| serialize(&conn, id, true)) {
        Some(mut v) => { v["available"] = json!(true); Ok(Json(v)) }
        None => Ok(Json(json!({"available": false, "message": "Belum ada rekomendasi pengadaan."}))),
    }
}

pub async fn generate(State(st): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult<(axum::http::StatusCode, Json<Value>)> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let source = body.get("forecast_source").and_then(|v| v.as_str()).unwrap_or("weekly").to_string();
    if !["weekly", "live", "fixed"].contains(&source.as_str()) { return Err(unprocessable("forecast_source tidak valid.")); }
    let period = as_i64(&body, "period_weeks", 4);
    if !(1..=12).contains(&period) { return Err(unprocessable("period_weeks harus antara 1 dan 12.")); }
    if source != "weekly" { require_admin(&user)?; }
    let notes = body.get("notes").and_then(|v| v.as_str()).map(|s| s.to_string());
    let id = create_recommendation(&conn, period, Some(user.id), notes, &source).map_err(unprocessable)?;
    Ok((axum::http::StatusCode::CREATED, Json(serialize(&conn, id, true).unwrap_or(json!({})))))
}

pub async fn simulate_handler(State(st): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let source = body.get("forecast_source").and_then(|v| v.as_str()).unwrap_or("weekly");
    if !["weekly", "live", "fixed"].contains(&source) { return Err(unprocessable("forecast_source tidak valid.")); }
    if source != "weekly" { require_admin(&user)?; }
    let period = body.get("period_weeks").and_then(|v| v.as_i64());
    if let Some(p) = period { if !(1..=12).contains(&p) { return Err(unprocessable("period_weeks harus antara 1 dan 12.")); } }
    for key in ["lead_time_days", "safety_stock_days", "rounding_unit"] {
        if let Some(v) = body.get(key).and_then(|v| v.as_i64()) {
            if v < 0 || v > 365 { return Err(unprocessable(format!("{key} di luar rentang."))); }
        }
    }
    let result = simulate(&conn, period, &body).map_err(unprocessable)?;
    Ok(Json(result))
}

pub async fn get_recommendation(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    serialize(&conn, id, true).map(Json).ok_or_else(|| not_found("Rekomendasi tidak ditemukan."))
}

pub async fn approve(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let row: Option<(String, String)> = conn.query_row("SELECT code, COALESCE(status,'draft') FROM procurement_recommendations WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    let (code, status) = row.ok_or_else(|| not_found("Rekomendasi tidak ditemukan."))?;
    if status != "draft" { return Err(bad("Hanya rekomendasi berstatus draf yang dapat disetujui.")); }
    let _ = conn.execute("UPDATE procurement_recommendations SET status = 'approved', updated_at = ?1 WHERE id = ?2", params![db_now(), id]);
    log_activity(&conn, Some(admin.id), "procurement", &format!("Rekomendasi {code} disetujui."), Some("procurement"), Some(id));
    notify(&conn, "procurement", "Rekomendasi disetujui", &format!("{code} siap diterima barangnya."), "success", None);
    Ok(Json(serialize(&conn, id, true).unwrap_or(json!({}))))
}

pub async fn cancel(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let row: Option<(String, String)> = conn.query_row("SELECT code, COALESCE(status,'draft') FROM procurement_recommendations WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    let (code, status) = row.ok_or_else(|| not_found("Rekomendasi tidak ditemukan."))?;
    if ["approved", "partially_received", "received"].contains(&status.as_str()) {
        return Err(bad("Rekomendasi yang sudah disetujui atau diterima tidak dapat dibatalkan."));
    }
    let _ = conn.execute("UPDATE procurement_recommendations SET status = 'cancelled', updated_at = ?1 WHERE id = ?2", params![db_now(), id]);
    log_activity(&conn, Some(admin.id), "procurement", &format!("Rekomendasi {code} dibatalkan."), Some("procurement"), Some(id));
    Ok(Json(serialize(&conn, id, true).unwrap_or(json!({}))))
}

pub async fn edit_item(State(st): State<Shared>, headers: HeaderMap, Path((id, item_id)): Path<(i64, i64)>, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let final_qty = body.get("final_qty").and_then(|v| v.as_i64()).ok_or_else(|| unprocessable("final_qty wajib diisi."))?;
    if !(0..=1_000_000).contains(&final_qty) { return Err(unprocessable("final_qty harus antara 0 dan 1000000.")); }
    let reason = body.get("reason").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if reason.chars().count() < 3 || reason.chars().count() > 400 { return Err(unprocessable("reason harus 3 sampai 400 karakter.")); }
    let status: Option<String> = conn.query_row("SELECT COALESCE(status,'draft') FROM procurement_recommendations WHERE id = ?1", params![id], |r| r.get(0)).optional().ok().flatten();
    let status = status.ok_or_else(|| not_found("Rekomendasi tidak ditemukan."))?;
    if status != "draft" { return Err(bad("Perubahan hanya dapat dilakukan pada draf.")); }
    let item: Option<(i64, String)> = conn.query_row(
        "SELECT i.recommendation_id, COALESCE(m.name,'obat') FROM procurement_items i LEFT JOIN medicines m ON m.id = i.medicine_id WHERE i.id = ?1",
        params![item_id], |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional().ok().flatten();
    let (rec_id, med_name) = match item { Some(v) if v.0 == id => v, _ => return Err(not_found("Item rekomendasi tidak ditemukan.")) };
    let _ = conn.execute("UPDATE procurement_items SET final_qty = ?1, adjustment_reason = ?2 WHERE id = ?3", params![final_qty, reason, item_id]);
    let total: f64 = conn.query_row("SELECT COALESCE(SUM(final_qty * unit_price),0) FROM procurement_items WHERE recommendation_id = ?1", params![id], |r| r.get(0)).unwrap_or(0.0);
    let _ = conn.execute("UPDATE procurement_recommendations SET total_estimated_cost = ?1, updated_at = ?2 WHERE id = ?3", params![py_round(total, 2), db_now(), id]);
    log_activity(&conn, Some(admin.id), "procurement", &format!("Jumlah {med_name} diubah menjadi {final_qty}."), Some("procurement_item"), Some(item_id));
    Ok(Json(serialize(&conn, rec_id, true).unwrap_or(json!({}))))
}

pub async fn receive(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let row: Option<(String, String)> = conn.query_row("SELECT code, COALESCE(status,'draft') FROM procurement_recommendations WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    let (code, status) = row.ok_or_else(|| not_found("Rekomendasi tidak ditemukan."))?;
    let fail = |m: String| -> ApiError { bad(m) };
    if status == "received" { return Err(fail("Rekomendasi ini sudah diterima lengkap; penerimaan ulang tidak diperbolehkan.".into())); }
    if status == "cancelled" { return Err(fail("Rekomendasi yang dibatalkan tidak dapat diterima barangnya.".into())); }
    if status != "approved" && status != "partially_received" { return Err(fail("Penerimaan barang hanya dapat dicatat untuk rekomendasi yang sudah disetujui.".into())); }
    let lines_in = body.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let lines: Vec<(i64, i64)> = lines_in.iter().map(|l| (l.get("item_id").and_then(|v| v.as_i64()).unwrap_or(0), l.get("quantity").and_then(|v| v.as_i64()).unwrap_or(0))).collect();
    if lines.is_empty() { return Err(fail("Pilih minimal satu item dengan jumlah diterima lebih dari 0.".into())); }
    let note_raw = body.get("note").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let clean_note = if note_raw.is_empty() { None } else { Some(note_raw.clone()) };
    if note_raw.chars().count() > 300 { return Err(fail("Catatan penerimaan maksimal 300 karakter.".into())); }
    // fetch items
    let mut items: HashMap<i64, (i64, i64, i64, i64, String, String)> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT i.id, COALESCE(i.final_qty,0), COALESCE(i.received_qty,0), i.medicine_id, COALESCE(m.name, ''), COALESCE(m.unit,'unit')
         FROM procurement_items i LEFT JOIN medicines m ON m.id = i.medicine_id WHERE i.recommendation_id = ?1",
    ) {
        if let Ok(rows) = stmt.query_map(params![id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?))) {
            for (iid, fq, rq, mid, name, unit) in rows.flatten() {
                items.insert(iid, (fq, rq, mid, iid, name, unit));
            }
        }
    }
    let mut planned: Vec<(i64, i64, i64, i64, String, String, i64)> = Vec::new();
    for (item_id, quantity) in &lines {
        let it = match items.get(item_id) { Some(v) => v, None => return Err(fail(format!("Item rekomendasi #{item_id} tidak ditemukan pada rekomendasi ini."))) };
        let (fq, rq, mid, iid, name, unit) = it;
        let name = if name.is_empty() { format!("Item #{iid}") } else { name.clone() };
        let unit = if unit.is_empty() { "unit".to_string() } else { unit.clone() };
        if *quantity <= 0 { return Err(fail("Jumlah diterima harus lebih dari 0.".into())); }
        let remaining = fq - rq;
        if *fq <= 0 { return Err(fail(format!("{name} tidak memiliki jumlah pembelian yang perlu diterima (0 {unit})."))); }
        if remaining <= 0 { return Err(fail(format!("{name} sudah diterima lengkap ({rq} dari {fq} {unit})."))); }
        if *quantity > remaining { return Err(fail(format!("Jumlah diterima untuk {name} melebihi sisa ({quantity} > {remaining} {unit})."))); }
        planned.push((*item_id, *quantity, *mid, *fq, name, unit, *rq));
    }
    let total: i64 = planned.iter().map(|p| p.1).sum();
    let receipt_count: i64 = conn.query_row("SELECT COUNT(*) FROM procurement_receipts WHERE recommendation_id = ?1", params![id], |r| r.get(0)).unwrap_or(0);
    let rcode = format!("{code}-R{:02}", receipt_count + 1);
    let now = db_now();
    let _ = conn.execute_batch("BEGIN IMMEDIATE");
    let result = (|| -> rusqlite::Result<()> {
        conn.execute("INSERT INTO procurement_receipts (code, recommendation_id, received_at, received_by, note, total_quantity) VALUES (?1,?2,?3,?4,?5,?6)", params![rcode, id, now, admin.id, clean_note, total])?;
        let receipt_id = conn.last_insert_rowid();
        let mut movement_note = format!("Penerimaan {rcode} untuk {code}");
        if let Some(n) = &clean_note { movement_note.push_str(&format!(": {n}")); }
        let movement_note: String = movement_note.chars().take(300).collect();
        for (item_id, quantity, med_id, _fq, _name, _unit, _rq) in &planned {
            let inv: Option<(i64, i64)> = conn.query_row("SELECT COALESCE(system_stock,0), COALESCE(physical_stock,0) FROM inventory WHERE medicine_id = ?1", params![med_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let (sys, phys) = match inv {
                Some(v) => v,
                None => {
                    conn.execute("INSERT INTO inventory (medicine_id, system_stock, physical_stock, updated_at) VALUES (?1, 0, 0, ?2)", params![med_id, now])?;
                    (0, 0)
                }
            };
            let before = phys;
            let after = before + quantity;
            conn.execute("UPDATE inventory SET physical_stock = ?1, system_stock = ?2, updated_at = ?3 WHERE medicine_id = ?4", params![after, sys + quantity, now, med_id])?;
            conn.execute("UPDATE procurement_items SET received_qty = COALESCE(received_qty,0) + ?1 WHERE id = ?2", params![quantity, item_id])?;
            conn.execute("INSERT INTO procurement_receipt_items (receipt_id, item_id, medicine_id, quantity, stock_before, stock_after) VALUES (?1,?2,?3,?4,?5,?6)", params![receipt_id, item_id, med_id, quantity, before, after])?;
            conn.execute("INSERT INTO inventory_movements (medicine_id, movement_date, stock_before, stock_after, change_type, quantity_change, user_id, note) VALUES (?1,?2,?3,?4,'penerimaan_pengadaan',?5,?6,?7)",
                params![med_id, now, before, after, quantity, admin.id, movement_note])?;
        }
        let remaining_after: i64 = {
            let mut stmt = conn.prepare("SELECT COALESCE(final_qty,0), COALESCE(received_qty,0) FROM procurement_items WHERE recommendation_id = ?1")?;
            let rows: Vec<(i64, i64)> = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?.flatten().collect();
            rows.into_iter().map(|(fq, rq)| (fq - rq).max(0)).sum()
        };
        let complete = remaining_after == 0;
        conn.execute("UPDATE procurement_recommendations SET status = ?1, received_at = ?2, received_by = ?3, updated_at = ?2 WHERE id = ?4",
            params![if complete { "received" } else { "partially_received" }, now, admin.id, id])?;
        Ok(())
    })();
    if let Err(e) = result { let _ = conn.execute_batch("ROLLBACK"); return Err(ApiError::new(500, e.to_string())); }
    let remaining_after: i64 = conn.query_row(
        "SELECT COALESCE(SUM(MAX(0, COALESCE(final_qty,0) - COALESCE(received_qty,0))),0) FROM procurement_items WHERE recommendation_id = ?1",
        params![id], |r| r.get(0),
    ).unwrap_or(0);
    let complete = remaining_after == 0;
    log_activity(&conn, Some(admin.id), "procurement",
        &format!("Penerimaan {rcode} untuk {code}: {total} unit dari {} item dicatat{}", planned.len(), if complete { " (diterima lengkap).".to_string() } else { format!(" (sisa {remaining_after} unit).") }),
        Some("procurement"), Some(id));
    if complete {
        notify(&conn, "procurement", "Pengadaan diterima lengkap", &format!("{rcode}: {code} telah diterima lengkap ({total} unit pada penerimaan ini)."), "success", None);
    } else {
        notify(&conn, "procurement", "Pengadaan diterima sebagian", &format!("{rcode}: {total} unit diterima untuk {code}; sisa {remaining_after} unit."), "info", None);
    }
    let _ = conn.execute_batch("COMMIT");
    Ok(Json(serialize(&conn, id, true).unwrap_or(json!({}))))
}

pub async fn export_recommendation(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>, Query(q): Query<HashMap<String, String>>) -> ApiResult<Response> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let fmt = q.get("fmt").cloned().unwrap_or_else(|| "pdf".into());
    let data = serialize(&conn, id, true).ok_or_else(|| not_found("Rekomendasi tidak ditemukan."))?;
    let code = data["code"].as_str().unwrap_or("").to_string();
    let columns: Vec<String> = ["Nama Obat", "Stok Saat Ini", "Prediksi Kebutuhan", "Stok Pengaman", "Rekomendasi", "Jumlah Final", "Subtotal", "Urgensi"].iter().map(|s| s.to_string()).collect();
    let rows: Vec<Vec<Value>> = data["items"].as_array().cloned().unwrap_or_default().iter().map(|item| {
        let urgency = item["urgency"].as_str().unwrap_or("");
        let title: String = urgency.chars().enumerate().map(|(i, c)| if i == 0 { c.to_uppercase().to_string() } else { c.to_string() }).collect();
        vec![
            item["name"].clone(),
            Value::String(fmt_dot0(item["current_stock"].as_f64().unwrap_or(0.0))),
            Value::String(fmt_dot0(item["predicted_demand"].as_f64().unwrap_or(0.0))),
            Value::String(fmt_dot0(item["safety_stock"].as_f64().unwrap_or(0.0))),
            Value::String(fmt_dot0(item["recommended_qty"].as_f64().unwrap_or(0.0))),
            Value::String(fmt_dot0(item["final_qty"].as_f64().unwrap_or(0.0))),
            Value::String(format!("Rp {}", fmt_dot0(item["subtotal"].as_f64().unwrap_or(0.0)))),
            Value::String(title),
        ]
    }).collect();
    let meta = vec![
        ("Periode".to_string(), format!("{} pekan", data["period_weeks"])),
        ("Status".to_string(), status_label(data["status"].as_str().unwrap_or("")).to_string()),
        ("Kode".to_string(), code.clone()),
    ];
    let filename = format!("Pengadaan_{code}");
    if fmt == "xlsx" { return Ok(xlsx_response("Rekomendasi Pengadaan", &meta, &columns, &rows, &filename)); }
    if fmt == "csv" { return Ok(csv_response(&columns, &rows, &filename)); }
    let summary = vec![
        ("Kode rekomendasi".to_string(), code.clone()),
        ("Status".to_string(), status_label(data["status"].as_str().unwrap_or("")).to_string()),
        ("Periode pengadaan".to_string(), format!("{} pekan", data["period_weeks"])),
        ("Jumlah item".to_string(), data["items"].as_array().map(|a| a.len()).unwrap_or(0).to_string()),
        ("Total perkiraan biaya".to_string(), format!("Rp {}", fmt_dot0(data["total_estimated_cost"].as_f64().unwrap_or(0.0)))),
        ("Barang diterima".to_string(), format!("{} dari {} unit", fmt_dot0(data["total_received_qty"].as_f64().unwrap_or(0.0)), fmt_dot0(data["total_units"].as_f64().unwrap_or(0.0)))),
    ];
    let headers: Vec<String> = ["Nama Obat", "Stok", "Prediksi", "Safety", "Saran", "Final", "Subtotal", "Urgensi"].iter().map(|s| s.to_string()).collect();
    let notes = "Rekomendasi dihitung dari prakiraan permintaan dikurangi stok fisik, ditambah stok pengaman dan kebutuhan lead time. Angka merupakan usulan, bukan keputusan otomatis.";
    Ok(pdf_response("Rekomendasi Pengadaan Obat", &meta, &summary, &headers, &rows, &filename, Some(notes)))
}

pub fn _unused(_: &Map<String, Value>) {}
