//! Medicines, sales, weather and inventory endpoints.
use crate::export::*;
use crate::util::*;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{Datelike, Duration};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;

pub fn stock_status(physical: f64, min_stock: f64) -> &'static str {
    if physical <= min_stock {
        "kritis"
    } else if physical < min_stock * 1.5 {
        "perlu_perhatian"
    } else {
        "aman"
    }
}

fn q_i64(q: &HashMap<String, String>, key: &str) -> Option<i64> {
    q.get(key).and_then(|v| v.parse().ok())
}

fn q_str(q: &HashMap<String, String>, key: &str) -> Option<String> {
    q.get(key).cloned()
}

// ------------------------- Medicines -------------------------

struct MedRow {
    id: i64,
    code: String,
    name: String,
    category: String,
    unit: String,
    price: f64,
    cost_price: f64,
    min_stock: i64,
    safety_stock: i64,
    avg_weekly_demand: f64,
    stock_thresholds_auto: bool,
    lead_time_days: i64,
    purchase_unit: String,
    is_priority: bool,
    is_demo: bool,
    is_active: bool,
    system_stock: i64,
    physical_stock: i64,
    last_opname_date: Option<String>,
}

fn map_med_row(r: &rusqlite::Row) -> rusqlite::Result<MedRow> {
    Ok(MedRow {
        id: r.get(0)?,
        code: r.get(1)?,
        name: r.get(2)?,
        category: r.get::<_, Option<String>>(3)?.unwrap_or_else(|| "Umum".into()),
        unit: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "Strip".into()),
        price: r.get::<_, Option<f64>>(5)?.unwrap_or(0.0),
        cost_price: r.get::<_, Option<f64>>(6)?.unwrap_or(0.0),
        min_stock: r.get::<_, Option<i64>>(7)?.unwrap_or(0),
        safety_stock: r.get::<_, Option<i64>>(8)?.unwrap_or(0),
        avg_weekly_demand: r.get::<_, Option<f64>>(9)?.unwrap_or(0.0),
        stock_thresholds_auto: r.get::<_, Option<bool>>(10)?.unwrap_or(true),
        lead_time_days: r.get::<_, Option<i64>>(11)?.unwrap_or(7),
        purchase_unit: r.get::<_, Option<String>>(12)?.unwrap_or_else(|| "Strip".into()),
        is_priority: r.get::<_, Option<bool>>(13)?.unwrap_or(false),
        is_demo: r.get::<_, Option<bool>>(14)?.unwrap_or(false),
        is_active: r.get::<_, Option<bool>>(15)?.unwrap_or(true),
        system_stock: r.get::<_, Option<i64>>(16)?.unwrap_or(0),
        physical_stock: r.get::<_, Option<i64>>(17)?.unwrap_or(0),
        last_opname_date: r.get(18)?,
    })
}

const MED_SELECT: &str = "SELECT m.id, m.code, m.name, m.category, m.unit, m.price, m.cost_price,
    m.min_stock, m.safety_stock, m.avg_weekly_demand, m.stock_thresholds_auto, m.lead_time_days,
    m.purchase_unit, m.is_priority, m.is_demo, m.is_active,
    COALESCE(i.system_stock,0), COALESCE(i.physical_stock,0), i.last_opname_date
    FROM medicines m LEFT JOIN inventory i ON i.medicine_id = m.id";

fn med_payload(m: &MedRow, include_cost: bool) -> Value {
    let mut v = json!({
        "id": m.id,
        "code": m.code,
        "name": m.name,
        "category": m.category,
        "unit": m.unit,
        "price": m.price,
        "min_stock": m.min_stock,
        "safety_stock": m.safety_stock,
        "avg_weekly_demand": m.avg_weekly_demand,
        "stock_thresholds_auto": m.stock_thresholds_auto,
        "lead_time_days": m.lead_time_days,
        "purchase_unit": m.purchase_unit,
        "is_priority": m.is_priority,
        "is_demo": m.is_demo,
        "is_active": m.is_active,
        "system_stock": m.system_stock,
        "physical_stock": m.physical_stock,
        "difference": m.physical_stock - m.system_stock,
        "stock_status": stock_status(m.physical_stock as f64, m.min_stock as f64),
        "last_opname_date": m.last_opname_date,
    });
    if include_cost {
        v["cost_price"] = json!(m.cost_price);
    }
    v
}

fn fetch_medicine(conn: &Connection, id: i64) -> Option<MedRow> {
    conn.query_row(&format!("{MED_SELECT} WHERE m.id = ?1"), params![id], map_med_row).optional().unwrap_or(None)
}

pub async fn list_medicines(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let include_inactive = q.get("include_inactive").map(|v| v == "true" || v == "1").unwrap_or(false);
    let term = q_str(&q, "q").unwrap_or_default().trim().to_string();
    let category = q_str(&q, "category").unwrap_or_default();
    let status_filter = q_str(&q, "status").unwrap_or_default();
    let mut sql = format!("{MED_SELECT} WHERE 1=1");
    if !include_inactive {
        sql.push_str(" AND COALESCE(m.is_active,1) = 1");
    }
    if !term.is_empty() {
        let escaped = term.replace('\'', "''");
        sql.push_str(&format!(" AND (m.name LIKE '%{escaped}%' COLLATE NOCASE OR m.code LIKE '%{escaped}%' COLLATE NOCASE)"));
    }
    let escaped_cat = category.replace('\'', "''");
    if !category.is_empty() {
        sql.push_str(&format!(" AND m.category = '{escaped_cat}'"));
    }
    sql.push_str(" ORDER BY m.name");
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let mut rows: Vec<Value> = stmt
        .query_map([], map_med_row)
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .map(|m| med_payload(&m, false))
        .collect();
    if !status_filter.is_empty() {
        rows.retain(|r| r["stock_status"] == Value::String(status_filter.clone()));
    }
    Ok(Json(Value::Array(rows)))
}

pub async fn medicine_categories(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let mut stmt = conn.prepare("SELECT DISTINCT category FROM medicines ORDER BY category").map_err(|e| ApiError::new(500, e.to_string()))?;
    let cats: Vec<String> = stmt
        .query_map([], |r| r.get::<_, Option<String>>(0))
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    Ok(Json(json!(cats)))
}

pub async fn get_medicine(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let m = fetch_medicine(&conn, id).ok_or_else(|| not_found("Obat tidak ditemukan."))?;
    Ok(Json(med_payload(&m, user.role == "admin")))
}

pub async fn create_medicine(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(p): Json<Value>,
) -> ApiResult<(axum::http::StatusCode, Json<Value>)> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let code = p.get("code").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if code.is_empty() || code.len() > 30 || name.len() < 2 || name.len() > 150 {
        return Err(unprocessable("Data obat tidak valid."));
    }
    let price = as_f64(&p, "price", f64::NAN);
    if !price.is_finite() || price < 0.0 {
        return Err(unprocessable("Harga tidak valid."));
    }
    let exists: Option<i64> = conn
        .query_row("SELECT id FROM medicines WHERE code = ?1", params![code], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    if exists.is_some() {
        return Err(ApiError::new(409, "Kode obat sudah digunakan."));
    }
    let lower_name: Option<i64> = conn
        .query_row("SELECT id FROM medicines WHERE lower(name) = lower(?1)", params![name], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    if lower_name.is_some() {
        return Err(ApiError::new(409, "Nama obat sudah terdaftar."));
    }
    let min_stock = as_i64(&p, "min_stock", 0);
    let safety_stock = as_i64(&p, "safety_stock", 0);
    let auto = min_stock == 0 && safety_stock == 0;
    let now = db_now();
    conn.execute(
        "INSERT INTO medicines (code, name, category, unit, price, cost_price, min_stock, safety_stock,
            stock_thresholds_auto, lead_time_days, purchase_unit, is_priority, is_demo, is_active, avg_weekly_demand, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, 1, 0, ?13, ?13)",
        params![
            code.trim(),
            name.trim(),
            p.get("category").and_then(|v| v.as_str()).unwrap_or("Umum"),
            p.get("unit").and_then(|v| v.as_str()).unwrap_or("Strip"),
            price,
            as_f64(&p, "cost_price", 0.0),
            min_stock,
            safety_stock,
            auto as i64,
            as_i64(&p, "lead_time_days", 7),
            p.get("purchase_unit").and_then(|v| v.as_str()).unwrap_or("Strip"),
            p.get("is_priority").and_then(|v| v.as_bool()).unwrap_or(false) as i64,
            now,
        ],
    )
    .map_err(|e| ApiError::new(500, e.to_string()))?;
    let med_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO inventory (medicine_id, system_stock, physical_stock, updated_at) VALUES (?1, ?2, ?3, ?4)",
        params![med_id, as_i64(&p, "system_stock", 0), as_i64(&p, "physical_stock", 0), now],
    )
    .map_err(|e| ApiError::new(500, e.to_string()))?;
    log_activity(&conn, Some(admin.id), "medicine", &format!("Obat {} ditambahkan.", name.trim()), Some("medicine"), Some(med_id));
    let m = fetch_medicine(&conn, med_id).unwrap();
    Ok((axum::http::StatusCode::CREATED, Json(med_payload(&m, true))))
}

pub async fn update_medicine(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(p): Json<Value>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let m = fetch_medicine(&conn, id).ok_or_else(|| not_found("Obat tidak ditemukan."))?;
    if let Some(code) = p.get("code").and_then(|v| v.as_str()) {
        if !code.is_empty() && code != m.code {
            let dup: Option<i64> = conn
                .query_row("SELECT id FROM medicines WHERE code = ?1 AND id != ?2", params![code, id], |r| r.get(0))
                .optional()
                .unwrap_or(None);
            if dup.is_some() {
                return Err(ApiError::new(409, "Kode obat sudah digunakan."));
            }
            let _ = conn.execute("UPDATE medicines SET code = ?1 WHERE id = ?2", params![code, id]);
        }
    }
    for field in ["name", "category", "unit", "purchase_unit"] {
        if let Some(v) = p.get(field).and_then(|v| v.as_str()) {
            let _ = conn.execute(&format!("UPDATE medicines SET {field} = ?1 WHERE id = ?2"), params![v, id]);
        }
    }
    for field in ["price", "cost_price"] {
        if let Some(v) = p.get(field).and_then(|v| v.as_f64()) {
            let _ = conn.execute(&format!("UPDATE medicines SET {field} = ?1 WHERE id = ?2"), params![v, id]);
        }
    }
    for field in ["min_stock", "safety_stock", "lead_time_days"] {
        if let Some(v) = p.get(field).and_then(|v| v.as_i64()) {
            let _ = conn.execute(&format!("UPDATE medicines SET {field} = ?1 WHERE id = ?2"), params![v, id]);
        }
    }
    for field in ["is_priority", "is_active"] {
        if let Some(v) = p.get(field).and_then(|v| v.as_bool()) {
            let _ = conn.execute(&format!("UPDATE medicines SET {field} = ?1 WHERE id = ?2"), params![v as i64, id]);
        }
    }
    if p.get("min_stock").map(|v| !v.is_null()).unwrap_or(false) || p.get("safety_stock").map(|v| !v.is_null()).unwrap_or(false) {
        let _ = conn.execute("UPDATE medicines SET stock_thresholds_auto = 0 WHERE id = ?1", params![id]);
    }
    let _ = conn.execute("UPDATE medicines SET updated_at = ?1 WHERE id = ?2", params![db_now(), id]);
    let m2 = fetch_medicine(&conn, id).unwrap();
    log_activity(&conn, Some(admin.id), "medicine", &format!("Data obat {} diperbarui.", m2.name), Some("medicine"), Some(id));
    if (m2.physical_stock as f64) <= (m2.min_stock as f64) {
        notify(&conn, "stock", "Stok kritis", &format!("{} berada pada level kritis.", m2.name), "danger", None);
    }
    Ok(Json(med_payload(&m2, true)))
}

pub async fn delete_medicine(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let m = fetch_medicine(&conn, id).ok_or_else(|| not_found("Obat tidak ditemukan."))?;
    let _ = conn.execute("UPDATE medicines SET is_active = 0, updated_at = ?1 WHERE id = ?2", params![db_now(), id]);
    log_activity(&conn, Some(admin.id), "medicine", &format!("Obat {} dinonaktifkan.", m.name), Some("medicine"), Some(id));
    Ok(Json(json!({"message": "Obat berhasil dinonaktifkan. Riwayat data permintaan tetap tersimpan."})))
}

// ------------------------- Demand stats -------------------------

pub fn demand_anchor(conn: &Connection) -> Option<chrono::NaiveDate> {
    let max_date: Option<String> = conn.query_row("SELECT MAX(sale_date) FROM sales", [], |r| r.get(0)).unwrap_or(None);
    max_date.and_then(|s| parse_date(&s)).map(monday)
}

pub fn recompute_demand_stats(conn: &Connection, ids: Option<&[i64]>) {
    let anchor = match demand_anchor(conn) {
        Some(a) => a,
        None => {
            if let Some(ids) = ids {
                for id in ids {
                    let _ = conn.execute("UPDATE medicines SET avg_weekly_demand = 0 WHERE id = ?1", params![id]);
                }
            }
            return;
        }
    };
    let start = anchor - Duration::weeks(11);
    let end = anchor + Duration::days(6);
    let target_ids: Vec<i64> = match ids {
        Some(ids) => {
            let mut v = ids.to_vec();
            v.sort();
            v.dedup();
            v
        }
        None => {
            let mut stmt = conn.prepare("SELECT id FROM medicines").unwrap();
            let v: Vec<i64> = stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect();
            v
        }
    };
    for id in target_ids {
        let total: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(quantity),0) FROM sales WHERE medicine_id = ?1 AND sale_date >= ?2 AND sale_date <= ?3",
                params![id, start.format("%Y-%m-%d").to_string(), end.format("%Y-%m-%d").to_string()],
                |r| r.get::<_, Option<f64>>(0),
            )
            .unwrap_or(Some(0.0))
            .unwrap_or(0.0);
        let average = (total / 12.0).max(0.0);
        let rounded = py_round(average, 1);
        let _ = conn.execute("UPDATE medicines SET avg_weekly_demand = ?1 WHERE id = ?2", params![rounded, id]);
        let auto: bool = conn
            .query_row("SELECT COALESCE(stock_thresholds_auto,1) FROM medicines WHERE id = ?1", params![id], |r| r.get(0))
            .unwrap_or(true);
        if auto && average > 0.0 {
            let min_stock = ((average * 1.2).ceil() as i64).max(1);
            let safety = ((average * 0.8).ceil() as i64).max(1);
            let _ = conn.execute("UPDATE medicines SET min_stock = ?1, safety_stock = ?2 WHERE id = ?3", params![min_stock, safety, id]);
        }
    }
}

// ------------------------- Sales -------------------------

fn sale_payload(sale_id: i64, code: &str, sale_date: &str, medicine_id: i64, medicine_name: &str,
                medicine_code: &str, unit: &str, quantity: i64, unit_price: f64, total_price: f64,
                is_demo: bool, source: &str) -> Value {
    json!({
        "id": sale_id, "transaction_code": code, "sale_date": sale_date, "medicine_id": medicine_id,
        "medicine_name": medicine_name, "medicine_code": medicine_code, "unit": unit,
        "quantity": quantity, "unit_price": unit_price, "total_price": total_price,
        "is_demo": is_demo, "source": source,
    })
}

fn sales_where(q: &HashMap<String, String>) -> String {
    let mut w = String::new();
    let term = q_str(q, "q").unwrap_or_default().trim().to_string();
    if !term.is_empty() {
        let e = term.replace('\'', "''");
        w.push_str(&format!(" AND (s.transaction_code LIKE '%{e}%' COLLATE NOCASE OR m.name LIKE '%{e}%' COLLATE NOCASE OR m.code LIKE '%{e}%' COLLATE NOCASE)"));
    }
    if let Some(mid) = q_i64(q, "medicine_id") {
        w.push_str(&format!(" AND s.medicine_id = {mid}"));
    }
    if let Some(start) = q_str(q, "start").filter(|s| parse_date(s).is_some()) {
        w.push_str(&format!(" AND s.sale_date >= '{}'", start));
    }
    if let Some(end) = q_str(q, "end").filter(|s| parse_date(s).is_some()) {
        w.push_str(&format!(" AND s.sale_date <= '{}'", end));
    }
    w
}

pub async fn list_sales(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let page = q_i64(&q, "page").unwrap_or(1).max(1);
    let page_size = q_i64(&q, "page_size").unwrap_or(15).clamp(1, 200);
    let sort_by = q_str(&q, "sort_by").unwrap_or_else(|| "sale_date".into());
    let sort_dir = q_str(&q, "sort_dir").unwrap_or_else(|| "desc".into());
    let where_sql = sales_where(&q);
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM sales s JOIN medicines m ON m.id = s.medicine_id WHERE 1=1{where_sql}"),
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let sort_col = match sort_by.as_str() {
        "quantity" => "s.quantity",
        "total_price" => "s.total_price",
        "medicine_name" => "m.name",
        "transaction_code" => "s.transaction_code",
        _ => "s.sale_date",
    };
    let dir = if sort_dir == "desc" { "DESC" } else { "ASC" };
    let sql = format!(
        "SELECT s.id, s.transaction_code, s.sale_date, s.medicine_id, m.name, m.code, m.unit,
                s.quantity, s.unit_price, s.total_price, s.is_demo, s.source
         FROM sales s JOIN medicines m ON m.id = s.medicine_id
         WHERE 1=1{where_sql} ORDER BY {sort_col} {dir}, s.id DESC LIMIT ?1 OFFSET ?2"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let items: Vec<Value> = stmt
        .query_map(params![page_size, (page - 1) * page_size], |r| {
            Ok(sale_payload(
                r.get(0)?, &r.get::<_, String>(1)?, &r.get::<_, String>(2)?, r.get(3)?, &r.get::<_, String>(4)?,
                &r.get::<_, String>(5)?, &r.get::<_, String>(6)?, r.get(7)?, r.get(8)?, r.get(9)?,
                r.get::<_, Option<bool>>(10)?.unwrap_or(false), &r.get::<_, Option<String>>(11)?.unwrap_or_default(),
            ))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();
    Ok(Json(json!({
        "items": items, "total": total, "page": page, "page_size": page_size,
        "pages": ((total + page_size - 1) / page_size).max(1),
    })))
}

pub async fn sales_summary(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let where_sql = sales_where(&q);
    let (quantity, revenue, count): (f64, f64, i64) = conn
        .query_row(
            &format!(
                "SELECT COALESCE(SUM(s.quantity),0), COALESCE(SUM(s.total_price),0), COUNT(s.id)
                 FROM sales s JOIN medicines m ON m.id = s.medicine_id WHERE 1=1{where_sql}"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0.0, 0.0, 0));
    Ok(Json(json!({"quantity": quantity as i64, "revenue": revenue, "transactions": count})))
}

pub async fn export_sales(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let fmt = q_str(&q, "fmt").unwrap_or_else(|| "csv".into());
    let where_sql = sales_where(&q);
    let sql = format!(
        "SELECT s.transaction_code, s.sale_date, m.code, m.name, s.quantity, m.unit, s.unit_price, s.total_price, s.source
         FROM sales s JOIN medicines m ON m.id = s.medicine_id WHERE 1=1{where_sql} ORDER BY s.sale_date DESC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows: Vec<Vec<Value>> = stmt
        .query_map([], |r| {
            Ok(vec![
                json!(r.get::<_, String>(0)?), json!(r.get::<_, String>(1)?), json!(r.get::<_, String>(2)?),
                json!(r.get::<_, String>(3)?), json!(r.get::<_, i64>(4)?), json!(r.get::<_, String>(5)?),
                json!(r.get::<_, f64>(6)?), json!(r.get::<_, f64>(7)?), json!(r.get::<_, Option<String>>(8)?.unwrap_or_default()),
            ])
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();
    let columns: Vec<String> = ["ID Transaksi", "Tanggal", "Kode Obat", "Nama Obat", "Jumlah", "Satuan", "Harga Satuan", "Total Harga", "Sumber"]
        .iter().map(|s| s.to_string()).collect();
    let meta = vec![
        ("Periode".to_string(), format!("{} s.d. {}", q_str(&q, "start").unwrap_or_else(|| "awal".into()), q_str(&q, "end").unwrap_or_else(|| "akhir".into()))),
        ("Jumlah baris".to_string(), rows.len().to_string()),
    ];
    if fmt == "xlsx" {
        Ok(xlsx_response("Data Penjualan", &meta, &columns, &rows, "Data_Penjualan"))
    } else {
        Ok(csv_response(&columns, &rows, "Data_Penjualan"))
    }
}

pub async fn get_sale(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let row = conn
        .query_row(
            "SELECT s.id, s.transaction_code, s.sale_date, s.medicine_id, COALESCE(m.name,''), COALESCE(m.code,''),
                    COALESCE(m.unit,''), s.quantity, s.unit_price, s.total_price, s.is_demo, s.source
             FROM sales s LEFT JOIN medicines m ON m.id = s.medicine_id WHERE s.id = ?1",
            params![id],
            |r| {
                Ok(sale_payload(
                    r.get(0)?, &r.get::<_, String>(1)?, &r.get::<_, String>(2)?, r.get(3)?, &r.get::<_, String>(4)?,
                    &r.get::<_, String>(5)?, &r.get::<_, String>(6)?, r.get(7)?, r.get(8)?, r.get(9)?,
                    r.get::<_, Option<bool>>(10)?.unwrap_or(false), &r.get::<_, Option<String>>(11)?.unwrap_or_default(),
                ))
            },
        )
        .optional()
        .unwrap_or(None);
    row.map(Json).ok_or_else(|| not_found("Transaksi tidak ditemukan."))
}

pub async fn create_sale(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(p): Json<Value>,
) -> ApiResult<(axum::http::StatusCode, Json<Value>)> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let medicine_id = as_i64(&p, "medicine_id", 0);
    let med = fetch_medicine(&conn, medicine_id).ok_or_else(|| bad("Obat tidak ditemukan atau sudah tidak aktif."))?;
    if !med.is_active {
        return Err(bad("Obat tidak ditemukan atau sudah tidak aktif."));
    }
    let sale_date = p.get("sale_date").and_then(|v| v.as_str()).and_then(parse_date).ok_or_else(|| unprocessable("Tanggal tidak valid."))?;
    if sale_date.year() < 2000 || sale_date.year() > 2100 {
        return Err(unprocessable("Tanggal tidak valid (tahun harus 2000-2100)."));
    }
    let quantity = as_i64(&p, "quantity", 0);
    if quantity <= 0 || quantity > 1_000_000 {
        return Err(unprocessable("Jumlah harus lebih dari 0."));
    }
    let unit_price_in = as_f64(&p, "unit_price", 0.0);
    if unit_price_in < 0.0 {
        return Err(unprocessable("Harga tidak boleh negatif."));
    }
    let requested_code = p.get("transaction_code").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let mut rng = rand::thread_rng();
    let code = if !requested_code.is_empty() {
        requested_code
    } else {
        format!("TRX-{}-{}-{}", sale_date.format("%Y%m%d"), med.code, rand::Rng::gen_range(&mut rng, 1000..=9999))
    };
    let dup: Option<i64> = conn
        .query_row("SELECT id FROM sales WHERE transaction_code = ?1 AND medicine_id = ?2", params![code, med.id], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    if dup.is_some() {
        return Err(ApiError::new(409, "Transaksi dengan ID tersebut sudah ada."));
    }
    let unit_price = if unit_price_in > 0.0 { unit_price_in } else { med.price };
    let total_price = py_round(quantity as f64 * unit_price, 2);
    conn.execute(
        "INSERT INTO sales (transaction_code, sale_date, medicine_id, quantity, unit_price, total_price, is_demo, source, created_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 'manual', ?7, ?8)",
        params![code, sale_date.format("%Y-%m-%d").to_string(), med.id, quantity, unit_price, total_price, user.id, db_now()],
    )
    .map_err(|e| ApiError::new(500, e.to_string()))?;
    let sale_id = conn.last_insert_rowid();
    recompute_demand_stats(&conn, Some(&[med.id]));
    log_activity(
        &conn, Some(user.id), "sale",
        &format!("Penjualan {} sebanyak {} {} ditambahkan.", med.name, quantity, med.unit),
        Some("sale"), None,
    );
    Ok((
        axum::http::StatusCode::CREATED,
        Json(sale_payload(sale_id, &code, &sale_date.format("%Y-%m-%d").to_string(), med.id, &med.name, &med.code, &med.unit, quantity, unit_price, total_price, false, "manual")),
    ))
}

pub async fn update_sale(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(p): Json<Value>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let existing = conn
        .query_row(
            "SELECT id, transaction_code, sale_date, medicine_id, quantity, unit_price, source, COALESCE(is_demo,0) FROM sales WHERE id = ?1",
            params![id],
            |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, f64>(5)?, r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "manual".into()), r.get::<_, bool>(7)?)),
        )
        .optional()
        .unwrap_or(None)
        .ok_or_else(|| not_found("Transaksi tidak ditemukan."))?;
    let (code, mut sale_date, mut medicine_id, mut quantity, mut unit_price, source, is_demo) = existing;
    let mut affected = vec![medicine_id];
    if let Some(d) = p.get("sale_date").and_then(|v| v.as_str()).and_then(parse_date) {
        sale_date = d.format("%Y-%m-%d").to_string();
    }
    if let Some(mid) = p.get("medicine_id").and_then(|v| v.as_i64()) {
        if fetch_medicine(&conn, mid).is_none() {
            return Err(bad("Obat tidak ditemukan."));
        }
        medicine_id = mid;
    }
    if let Some(q) = p.get("quantity").and_then(|v| v.as_i64()) {
        if q <= 0 || q > 1_000_000 {
            return Err(unprocessable("Jumlah harus lebih dari 0."));
        }
        quantity = q;
    }
    if let Some(up) = p.get("unit_price").and_then(|v| v.as_f64()) {
        if up < 0.0 {
            return Err(unprocessable("Harga tidak boleh negatif."));
        }
        unit_price = up;
    }
    let total = py_round(quantity as f64 * unit_price, 2);
    affected.push(medicine_id);
    conn.execute(
        "UPDATE sales SET sale_date = ?1, medicine_id = ?2, quantity = ?3, unit_price = ?4, total_price = ?5 WHERE id = ?6",
        params![sale_date, medicine_id, quantity, unit_price, total, id],
    )
    .map_err(|e| ApiError::new(500, e.to_string()))?;
    affected.sort();
    affected.dedup();
    recompute_demand_stats(&conn, Some(&affected));
    log_activity(&conn, Some(user.id), "sale", &format!("Transaksi {code} diperbarui."), Some("sale"), Some(id));
    let med = fetch_medicine(&conn, medicine_id);
    let (name, mcode, unit) = med.map(|m| (m.name, m.code, m.unit)).unwrap_or_default();
    Ok(Json(sale_payload(id, &code, &sale_date, medicine_id, &name, &mcode, &unit, quantity, unit_price, total, is_demo, &source)))
}

pub async fn delete_sale(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let row: Option<(String, i64)> = conn
        .query_row("SELECT transaction_code, medicine_id FROM sales WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .unwrap_or(None);
    let (code, medicine_id) = row.ok_or_else(|| not_found("Transaksi tidak ditemukan."))?;
    log_activity(&conn, Some(user.id), "sale", &format!("Transaksi {code} dihapus."), Some("sale"), Some(id));
    let _ = conn.execute("DELETE FROM sales WHERE id = ?1", params![id]);
    recompute_demand_stats(&conn, Some(&[medicine_id]));
    Ok(Json(json!({"message": "Transaksi berhasil dihapus."})))
}

// ------------------------- Weather -------------------------

fn weather_payload(id: i64, date: &str, temperature: f64, rainfall: f64, humidity: f64, source: &str, is_demo: bool) -> Value {
    json!({
        "id": id, "weather_date": date, "temperature": temperature, "rainfall": rainfall,
        "humidity": humidity, "source": source, "is_demo": is_demo,
    })
}

pub async fn bmkg_status(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    Ok(Json(bmkg_status_value(&st)))
}

pub fn bmkg_status_value(st: &AppState) -> Value {
    let mut result = json!({
        "source": "BMKG", "location": "Krandegan, Banjarnegara", "days": [], "updated": null, "state": "loading",
    });
    let path = st.storage_dir.join("prakiraan-bmkg.json");
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(cached) = serde_json::from_str::<Value>(&text) {
            if let (Some(updated), Some(days)) = (cached.get("updated").and_then(|v| v.as_str()), cached.get("days").and_then(|v| v.as_array())) {
                if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(updated).or_else(|_| chrono::DateTime::parse_from_str(updated, "%Y-%m-%dT%H:%M:%S%.f%:z")) {
                    let age = (chrono::Local::now().fixed_offset() - dt).num_seconds();
                    let today_s = chrono::Local::now().format("%Y-%m-%d").to_string();
                    let valid: Vec<Value> = days
                        .iter()
                        .filter(|d| d.get("date").and_then(|v| v.as_str()).map(|s| s >= today_s.as_str()).unwrap_or(false)
                            && d.get("low").map(|v| v.is_number()).unwrap_or(false)
                            && d.get("high").map(|v| v.is_number()).unwrap_or(false))
                        .cloned()
                        .collect();
                    if !valid.is_empty() && (0..=86400).contains(&age) {
                        result["days"] = json!(valid);
                        result["updated"] = json!(updated);
                        result["state"] = json!(if age > 3700 { "cached" } else { "online" });
                    }
                }
            }
        }
    }
    result
}

pub async fn bmkg_refresh(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let mut info = bmkg_status_value(&st);
    let count = info["days"].as_array().map(|a| a.len()).unwrap_or(0);
    let state = info["state"].as_str().unwrap_or("offline").to_string();
    let message = match state.as_str() {
        "online" => format!("Prakiraan BMKG tersedia untuk {count} hari."),
        "cached" => "Koneksi BMKG terganggu. Menampilkan data tersimpan.".to_string(),
        "offline" | "loading" => "BMKG belum dapat dihubungi. Aplikasi akan mencoba kembali.".to_string(),
        _ => "Menghubungi BMKG…".to_string(),
    };
    info["count"] = json!(count);
    info["message"] = json!(message);
    Ok(Json(info))
}

pub async fn list_weather(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let page = q_i64(&q, "page").unwrap_or(1).max(1);
    let page_size = q_i64(&q, "page_size").unwrap_or(15).clamp(1, 200);
    let mut w = String::new();
    if let Some(start) = q_str(&q, "start").filter(|s| parse_date(s).is_some()) {
        w.push_str(&format!(" AND weather_date >= '{start}'"));
    }
    if let Some(end) = q_str(&q, "end").filter(|s| parse_date(s).is_some()) {
        w.push_str(&format!(" AND weather_date <= '{end}'"));
    }
    if let Some(term) = q_str(&q, "q").filter(|s| !s.is_empty()) {
        let e = term.replace('\'', "''");
        w.push_str(&format!(" AND CAST(weather_date AS TEXT) LIKE '%{e}%' COLLATE NOCASE"));
    }
    let total: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM weather_data WHERE 1=1{w}"), [], |r| r.get(0)).unwrap_or(0);
    let mut stmt = conn.prepare(&format!("SELECT id, weather_date, temperature, rainfall, humidity, source, is_demo FROM weather_data WHERE 1=1{w} ORDER BY weather_date DESC LIMIT ?1 OFFSET ?2")).map_err(|e| ApiError::new(500, e.to_string()))?;
    let items: Vec<Value> = stmt
        .query_map(params![page_size, (page - 1) * page_size], |r| {
            Ok(weather_payload(r.get(0)?, &r.get::<_, String>(1)?, r.get::<_, Option<f64>>(2)?.unwrap_or(0.0), r.get::<_, Option<f64>>(3)?.unwrap_or(0.0), r.get::<_, Option<f64>>(4)?.unwrap_or(0.0), &r.get::<_, Option<String>>(5)?.unwrap_or_default(), r.get::<_, Option<bool>>(6)?.unwrap_or(false)))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();
    Ok(Json(json!({"items": items, "total": total, "page": page, "page_size": page_size, "pages": ((total + page_size - 1) / page_size).max(1)})))
}

pub async fn weather_summary(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let weeks = q_i64(&q, "weeks").unwrap_or(12).clamp(1, 104);
    let latest: Option<String> = conn.query_row("SELECT MAX(weather_date) FROM weather_data", [], |r| r.get(0)).unwrap_or(None);
    let empty = json!({
        "temperature": null, "rainfall": null, "humidity": null, "labels": [],
        "temperature_series": [], "rainfall_series": [], "humidity_series": [],
        "source": "-", "updated_at": null, "daily_count": 0,
    });
    let latest_date = match latest.as_deref().and_then(parse_date) {
        Some(d) => d,
        None => return Ok(Json(empty)),
    };
    let first = latest_date - Duration::days(weeks * 7 - 1);
    let mut stmt = conn
        .prepare("SELECT weather_date, temperature, rainfall, humidity FROM weather_data WHERE weather_date >= ?1 ORDER BY weather_date")
        .map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows: Vec<(chrono::NaiveDate, f64, f64, f64)> = stmt
        .query_map(params![first.format("%Y-%m-%d").to_string()], |r| {
            let d: String = r.get(0)?;
            Ok((parse_date(&d), r.get::<_, Option<f64>>(1)?.unwrap_or(0.0), r.get::<_, Option<f64>>(2)?.unwrap_or(0.0), r.get::<_, Option<f64>>(3)?.unwrap_or(0.0)))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .filter_map(|(d, t, r, h)| d.map(|d| (d, t, r, h)))
        .collect();
    if rows.is_empty() {
        return Ok(Json(empty));
    }
    let latest_in_rows = rows.iter().map(|r| r.0).max().unwrap();
    let cutoff = latest_in_rows - Duration::days(weeks * 7 - 1);
    let recent: Vec<(chrono::NaiveDate, f64, f64, f64)> = rows.into_iter().filter(|r| r.0 >= cutoff).collect();
    // group by monday
    let mut groups: Vec<(chrono::NaiveDate, f64, f64, f64, f64, usize)> = Vec::new();
    for (d, t, r, h) in &recent {
        let wk = monday(*d);
        if let Some(g) = groups.iter_mut().find(|g| g.0 == wk) {
            g.1 += *t; g.2 += *r; g.3 += *h; g.5 += 1;
        } else {
            groups.push((wk, *t, *r, *h, 1.0, 1));
        }
    }
    groups.sort_by_key(|g| g.0);
    if groups.len() > weeks as usize {
        groups = groups.split_off(groups.len() - weeks as usize);
        let min_week = groups[0].0;
        let kept: Vec<(chrono::NaiveDate, f64, f64, f64)> = recent.into_iter().filter(|r| monday(r.0) >= min_week).collect();
        let avg_t = kept.iter().map(|r| r.1).sum::<f64>() / kept.len() as f64;
        let sum_r = kept.iter().map(|r| r.2).sum::<f64>();
        let avg_h = kept.iter().map(|r| r.3).sum::<f64>() / kept.len() as f64;
        let labels: Vec<String> = groups.iter().map(|g| g.0.format("%d %b").to_string()).collect();
        let source: String = conn
            .query_row("SELECT source FROM weather_data ORDER BY updated_at DESC LIMIT 1", [], |r| r.get(0))
            .unwrap_or_else(|_| "-".into());
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM weather_data", [], |r| r.get(0)).unwrap_or(0);
        return Ok(Json(json!({
            "temperature": py_round(avg_t, 1),
            "rainfall": py_round(sum_r, 1),
            "humidity": py_round(avg_h, 1),
            "labels": labels,
            "temperature_series": groups.iter().map(|g| py_round(g.1 / g.5 as f64, 1)).collect::<Vec<_>>(),
            "rainfall_series": groups.iter().map(|g| py_round(g.2, 1)).collect::<Vec<_>>(),
            "humidity_series": groups.iter().map(|g| py_round(g.3 / g.5 as f64, 1)).collect::<Vec<_>>(),
            "source": source,
            "updated_at": latest_in_rows.format("%Y-%m-%d").to_string(),
            "daily_count": count,
            "is_demo": false,
        })));
    }
    let avg_t = recent.iter().map(|r| r.1).sum::<f64>() / recent.len() as f64;
    let sum_r = recent.iter().map(|r| r.2).sum::<f64>();
    let avg_h = recent.iter().map(|r| r.3).sum::<f64>() / recent.len() as f64;
    let source: String = conn.query_row("SELECT source FROM weather_data ORDER BY updated_at DESC LIMIT 1", [], |r| r.get(0)).unwrap_or_else(|_| "-".into());
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM weather_data", [], |r| r.get(0)).unwrap_or(0);
    Ok(Json(json!({
        "temperature": py_round(avg_t, 1),
        "rainfall": py_round(sum_r, 1),
        "humidity": py_round(avg_h, 1),
        "labels": groups.iter().map(|g| g.0.format("%d %b").to_string()).collect::<Vec<_>>(),
        "temperature_series": groups.iter().map(|g| py_round(g.1 / g.5 as f64, 1)).collect::<Vec<_>>(),
        "rainfall_series": groups.iter().map(|g| py_round(g.2, 1)).collect::<Vec<_>>(),
        "humidity_series": groups.iter().map(|g| py_round(g.3 / g.5 as f64, 1)).collect::<Vec<_>>(),
        "source": source,
        "updated_at": latest_in_rows.format("%Y-%m-%d").to_string(),
        "daily_count": count,
        "is_demo": false,
    })))
}

pub async fn export_weather(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let fmt = q_str(&q, "fmt").unwrap_or_else(|| "csv".into());
    let mut w = String::new();
    if let Some(s) = q_str(&q, "start").filter(|s| parse_date(s).is_some()) { w.push_str(&format!(" AND weather_date >= '{s}'")); }
    if let Some(e) = q_str(&q, "end").filter(|s| parse_date(s).is_some()) { w.push_str(&format!(" AND weather_date <= '{e}'")); }
    let mut stmt = conn.prepare(&format!("SELECT weather_date, temperature, rainfall, humidity, source FROM weather_data WHERE 1=1{w} ORDER BY weather_date")).map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows: Vec<Vec<Value>> = stmt
        .query_map([], |r| Ok(vec![json!(r.get::<_, String>(0)?), json!(r.get::<_, Option<f64>>(1)?.unwrap_or(0.0)), json!(r.get::<_, Option<f64>>(2)?.unwrap_or(0.0)), json!(r.get::<_, Option<f64>>(3)?.unwrap_or(0.0)), json!(r.get::<_, Option<String>>(4)?.unwrap_or_default())]))
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();
    let columns: Vec<String> = ["Tanggal", "Suhu (°C)", "Curah Hujan (mm)", "Kelembapan (%)", "Sumber"].iter().map(|s| s.to_string()).collect();
    let meta = vec![("Jumlah baris".to_string(), rows.len().to_string())];
    if fmt == "xlsx" {
        Ok(xlsx_response("Data Cuaca Harian", &meta, &columns, &rows, "Data_Cuaca"))
    } else {
        Ok(csv_response(&columns, &rows, "Data_Cuaca"))
    }
}

pub async fn create_weather(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(p): Json<Value>,
) -> ApiResult<(axum::http::StatusCode, Json<Value>)> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let date = p.get("weather_date").and_then(|v| v.as_str()).and_then(parse_date).ok_or_else(|| unprocessable("Tanggal tidak valid."))?;
    let temperature = as_f64(&p, "temperature", f64::NAN);
    let rainfall = p.get("rainfall").map(|v| v.as_f64().unwrap_or(f64::NAN)).unwrap_or(0.0);
    let humidity = as_f64(&p, "humidity", f64::NAN);
    if !(temperature.is_finite() && (-10.0..=60.0).contains(&temperature)) { return Err(unprocessable("Suhu di luar rentang wajar.")); }
    if !rainfall.is_finite() || !(0.0..=1000.0).contains(&rainfall) { return Err(unprocessable("Curah hujan tidak valid.")); }
    if !(humidity.is_finite() && (0.0..=100.0).contains(&humidity)) { return Err(unprocessable("Kelembapan harus 0-100%.")); }
    let ds = date.format("%Y-%m-%d").to_string();
    let exists: Option<i64> = conn.query_row("SELECT id FROM weather_data WHERE weather_date = ?1", params![ds], |r| r.get(0)).optional().unwrap_or(None);
    if exists.is_some() {
        return Err(ApiError::new(409, "Data cuaca untuk tanggal tersebut sudah ada."));
    }
    let now = db_now();
    conn.execute(
        "INSERT INTO weather_data (weather_date, temperature, rainfall, humidity, source, is_demo, updated_at) VALUES (?1, ?2, ?3, ?4, 'Input manual', 0, ?5)",
        params![ds, temperature, rainfall, humidity, now],
    ).map_err(|e| ApiError::new(500, e.to_string()))?;
    let id = conn.last_insert_rowid();
    log_activity(&conn, Some(admin.id), "weather", &format!("Data cuaca {ds} ditambahkan."), Some("weather"), None);
    Ok((axum::http::StatusCode::CREATED, Json(weather_payload(id, &ds, temperature, rainfall, humidity, "Input manual", false))))
}

pub async fn update_weather(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(p): Json<Value>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let date: Option<String> = conn.query_row("SELECT weather_date FROM weather_data WHERE id = ?1", params![id], |r| r.get(0)).optional().unwrap_or(None);
    let date = date.ok_or_else(|| not_found("Data cuaca tidak ditemukan."))?;
    for field in ["temperature", "rainfall", "humidity"] {
        if let Some(v) = p.get(field).and_then(|v| v.as_f64()) {
            let _ = conn.execute(&format!("UPDATE weather_data SET {field} = ?1 WHERE id = ?2"), params![v, id]);
        }
    }
    let _ = conn.execute("UPDATE weather_data SET updated_at = ?1 WHERE id = ?2", params![db_now(), id]);
    log_activity(&conn, Some(admin.id), "weather", &format!("Data cuaca {date} diperbarui."), Some("weather"), Some(id));
    Ok(Json(json!({"message": "Data cuaca diperbarui."})))
}

pub async fn delete_weather(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let date: Option<String> = conn.query_row("SELECT weather_date FROM weather_data WHERE id = ?1", params![id], |r| r.get(0)).optional().unwrap_or(None);
    let date = date.ok_or_else(|| not_found("Data cuaca tidak ditemukan."))?;
    log_activity(&conn, Some(admin.id), "weather", &format!("Data cuaca {date} dihapus."), Some("weather"), Some(id));
    let _ = conn.execute("DELETE FROM weather_data WHERE id = ?1", params![id]);
    Ok(Json(json!({"message": "Data cuaca dihapus."})))
}

// ------------------------- Inventory -------------------------

pub fn inventory_rows(conn: &Connection) -> Vec<Value> {
    let mut stmt = match conn.prepare(
        "SELECT i.id, m.id, m.code, m.name, m.category, m.unit, m.price,
                COALESCE(i.system_stock,0), COALESCE(i.physical_stock,0), m.min_stock, m.safety_stock,
                m.avg_weekly_demand, m.stock_thresholds_auto, i.last_opname_date, i.updated_at, m.is_priority
         FROM medicines m LEFT JOIN inventory i ON i.medicine_id = m.id
         WHERE COALESCE(m.is_active,1) = 1 ORDER BY m.name",
    ) { Ok(s) => s, Err(_) => return vec![] };
    let rows: Vec<Value> = stmt
        .query_map([], |r| {
            let system_stock: i64 = r.get(7)?;
            let physical_stock: i64 = r.get(8)?;
            let min_stock: i64 = r.get::<_, Option<i64>>(9)?.unwrap_or(0);
            let last_opname: Option<String> = r.get(13)?;
            let updated: Option<String> = r.get(14)?;
            Ok(json!({
                "inventory_id": r.get::<_, Option<i64>>(0)?,
                "medicine_id": r.get::<_, i64>(1)?,
                "code": r.get::<_, String>(2)?,
                "name": r.get::<_, String>(3)?,
                "category": r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "Umum".into()),
                "unit": r.get::<_, Option<String>>(5)?.unwrap_or_else(|| "Strip".into()),
                "price": r.get::<_, Option<f64>>(6)?.unwrap_or(0.0),
                "system_stock": system_stock,
                "physical_stock": physical_stock,
                "difference": physical_stock - system_stock,
                "min_stock": min_stock,
                "safety_stock": r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                "avg_weekly_demand": r.get::<_, Option<f64>>(11)?.unwrap_or(0.0),
                "stock_thresholds_auto": r.get::<_, Option<bool>>(12)?.unwrap_or(true),
                "status": stock_status(physical_stock as f64, min_stock as f64),
                "last_opname_date": last_opname,
                "updated_at": updated.map(|u| iso_from_db(&u)),
                "is_priority": r.get::<_, Option<bool>>(15)?.unwrap_or(false),
            }))
        })
        .map_err(|_| ())
        .map(|it| it.flatten().collect())
        .unwrap_or_default();
    rows
}

fn filter_inventory(rows: Vec<Value>, q: &HashMap<String, String>) -> Vec<Value> {
    let term = q_str(q, "q").unwrap_or_default().to_lowercase();
    let category = q_str(q, "category").unwrap_or_default();
    let status = q_str(q, "status").unwrap_or_default();
    rows.into_iter()
        .filter(|r| {
            let name = r["name"].as_str().unwrap_or("").to_lowercase();
            let code = r["code"].as_str().unwrap_or("").to_lowercase();
            (term.is_empty() || name.contains(&term) || code.contains(&term))
                && (category.is_empty() || r["category"] == category)
                && (status.is_empty() || r["status"] == status)
        })
        .collect()
}

pub async fn list_inventory(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    Ok(Json(json!(filter_inventory(inventory_rows(&conn), &q))))
}

pub async fn inventory_summary(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let rows = filter_inventory(inventory_rows(&conn), &q);
    let mut aman = 0i64; let mut perlu = 0i64; let mut kritis = 0i64;
    let mut total_units = 0i64; let mut total_system = 0i64;
    let mut last_opname: Option<String> = None;
    for r in &rows {
        match r["status"].as_str().unwrap_or("") {
            "aman" => aman += 1,
            "perlu_perhatian" => perlu += 1,
            "kritis" => kritis += 1,
            _ => {}
        }
        total_units += r["physical_stock"].as_i64().unwrap_or(0);
        total_system += r["system_stock"].as_i64().unwrap_or(0);
        if let Some(d) = r["last_opname_date"].as_str() {
            if last_opname.as_deref().map(|x| d > x).unwrap_or(true) {
                last_opname = Some(d.to_string());
            }
        }
    }
    let total = rows.len().max(1) as f64;
    Ok(Json(json!({
        "aman": aman, "perlu_perhatian": perlu, "kritis": kritis, "total": rows.len(),
        "total_units": total_units, "total_system": total_system, "difference": total_units - total_system,
        "percent_aman": py_round(aman as f64 / total * 100.0, 1),
        "percent_perhatian": py_round(perlu as f64 / total * 100.0, 1),
        "percent_kritis": py_round(kritis as f64 / total * 100.0, 1),
        "last_opname_date": last_opname,
    })))
}

pub async fn list_movements(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let page = q_i64(&q, "page").unwrap_or(1).max(1);
    let page_size = q_i64(&q, "page_size").unwrap_or(20).clamp(1, 200);
    let medicine_filter = q_i64(&q, "medicine_id");
    let total: i64 = if let Some(mid) = medicine_filter {
        conn.query_row("SELECT COUNT(*) FROM inventory_movements WHERE medicine_id = ?1", params![mid], |r| r.get(0)).unwrap_or(0)
    } else {
        conn.query_row("SELECT COUNT(*) FROM inventory_movements", [], |r| r.get(0)).unwrap_or(0)
    };
    let sql = format!(
        "SELECT mv.id, mv.medicine_id, m.name, mv.movement_date, mv.stock_before, mv.stock_after,
                mv.change_type, mv.quantity_change, COALESCE(u.full_name,'Sistem'), mv.note
         FROM inventory_movements mv JOIN medicines m ON m.id = mv.medicine_id
         LEFT JOIN users u ON u.id = mv.user_id {} ORDER BY mv.movement_date DESC LIMIT ?1 OFFSET ?2",
        if medicine_filter.is_some() { "WHERE mv.medicine_id = ?3" } else { "" }
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let mapper = |r: &rusqlite::Row| -> rusqlite::Result<Value> {
        let date: String = r.get(3)?;
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "medicine_id": r.get::<_, i64>(1)?, "medicine_name": r.get::<_, String>(2)?,
            "date": iso_from_db(&date), "stock_before": r.get::<_, i64>(4)?, "stock_after": r.get::<_, i64>(5)?,
            "change_type": r.get::<_, String>(6)?, "quantity_change": r.get::<_, i64>(7)?,
            "user": r.get::<_, String>(8)?, "note": r.get::<_, Option<String>>(9)?,
        }))
    };
    let items: Vec<Value> = if let Some(mid) = medicine_filter {
        stmt.query_map(params![page_size, (page - 1) * page_size, mid], mapper).map_err(|e| ApiError::new(500, e.to_string()))?.flatten().collect()
    } else {
        stmt.query_map(params![page_size, (page - 1) * page_size], mapper).map_err(|e| ApiError::new(500, e.to_string()))?.flatten().collect()
    };
    Ok(Json(json!({"items": items, "total": total, "page": page, "page_size": page_size, "pages": ((total + page_size - 1) / page_size).max(1)})))
}

pub async fn export_inventory(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let fmt = q_str(&q, "fmt").unwrap_or_else(|| "csv".into());
    let rows_src = inventory_rows(&conn);
    let rows: Vec<Vec<Value>> = rows_src
        .iter()
        .map(|r| {
            let status = r["status"].as_str().unwrap_or("").replace('_', " ");
            let status = status.split_whitespace().map(|w| {
                let mut c = w.chars();
                match c.next() { Some(f) => f.to_uppercase().collect::<String>() + c.as_str(), None => String::new() }
            }).collect::<Vec<_>>().join(" ");
            vec![
                r["code"].clone(), r["name"].clone(), r["category"].clone(), r["unit"].clone(),
                r["system_stock"].clone(), r["physical_stock"].clone(), r["difference"].clone(),
                r["min_stock"].clone(), json!(status), json!(r["last_opname_date"].as_str().unwrap_or("-")),
            ]
        })
        .collect();
    let columns: Vec<String> = ["Kode Obat", "Nama Obat", "Kategori", "Satuan", "Stok Sistem", "Stok Fisik", "Selisih", "Minimum Stok", "Status", "Tanggal Opname"].iter().map(|s| s.to_string()).collect();
    let meta = vec![("Jumlah obat".to_string(), rows.len().to_string()), ("Sumber".to_string(), "Stock opname terakhir (data aktual)".to_string())];
    if fmt == "xlsx" {
        Ok(xlsx_response("Laporan Persediaan Obat", &meta, &columns, &rows, "Data_Stok"))
    } else {
        Ok(csv_response(&columns, &rows, "Data_Stok"))
    }
}

pub async fn adjust_stock(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(medicine_id): Path<i64>,
    Json(p): Json<Value>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let med = fetch_medicine(&conn, medicine_id).ok_or_else(|| not_found("Obat tidak ditemukan."))?;
    let system_stock = p.get("system_stock").and_then(|v| v.as_i64());
    let physical_stock = p.get("physical_stock").and_then(|v| v.as_i64());
    if system_stock.map(|v| v < 0).unwrap_or(false) || physical_stock.map(|v| v < 0).unwrap_or(false) {
        return Err(unprocessable("Stok tidak boleh negatif."));
    }
    let note = p.get("note").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if note.len() < 3 || note.len() > 300 {
        return Err(unprocessable("Catatan minimal 3 karakter."));
    }
    let change_type = p.get("change_type").and_then(|v| v.as_str()).unwrap_or("koreksi").to_string();
    if !["opname", "penambahan", "pengurangan", "koreksi"].contains(&change_type.as_str()) {
        return Err(unprocessable("Jenis perubahan tidak valid."));
    }
    let inv: Option<(i64, Option<i64>, Option<i64>)> = conn
        .query_row("SELECT id, system_stock, physical_stock FROM inventory WHERE medicine_id = ?1", params![medicine_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .unwrap_or(None);
    let (inv_id, old_system, old_physical) = match inv {
        Some((id, s, ph)) => (id, s.unwrap_or(0), ph.unwrap_or(0)),
        None => {
            conn.execute("INSERT INTO inventory (medicine_id, system_stock, physical_stock, updated_at) VALUES (?1, 0, 0, ?2)", params![medicine_id, db_now()]).map_err(|e| ApiError::new(500, e.to_string()))?;
            (conn.last_insert_rowid(), 0, 0)
        }
    };
    let before = old_physical;
    let new_system = system_stock.unwrap_or(old_system);
    let new_physical = physical_stock.unwrap_or(old_physical);
    let mut last_opname: Option<String> = conn.query_row("SELECT last_opname_date FROM inventory WHERE id = ?1", params![inv_id], |r| r.get(0)).optional().unwrap_or(None);
    if let Some(d) = p.get("last_opname_date").and_then(|v| v.as_str()).and_then(parse_date) {
        last_opname = Some(d.format("%Y-%m-%d").to_string());
    } else if change_type == "opname" {
        last_opname = Some(today().format("%Y-%m-%d").to_string());
    }
    conn.execute(
        "UPDATE inventory SET system_stock = ?1, physical_stock = ?2, last_opname_date = ?3, updated_at = ?4 WHERE id = ?5",
        params![new_system, new_physical, last_opname, db_now(), inv_id],
    ).map_err(|e| ApiError::new(500, e.to_string()))?;
    let after = new_physical;
    conn.execute(
        "INSERT INTO inventory_movements (medicine_id, movement_date, stock_before, stock_after, change_type, quantity_change, user_id, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![medicine_id, db_now(), before, after, change_type, after - before, user.id, note],
    ).map_err(|e| ApiError::new(500, e.to_string()))?;
    log_activity(&conn, Some(user.id), "stock", &format!("Stok {} disesuaikan dari {} menjadi {} ({}).", med.name, before, after, change_type), Some("inventory"), Some(inv_id));
    let status_value = stock_status(after as f64, med.min_stock as f64);
    if status_value == "kritis" {
        notify(&conn, "stock", "Stok kritis", &format!("{} tersisa {} {}.", med.name, after, med.unit), "danger", None);
    } else if status_value == "perlu_perhatian" {
        notify(&conn, "stock", "Stok perlu perhatian", &format!("{} tersisa {} {}.", med.name, after, med.unit), "warning", None);
    }
    Ok(Json(json!({
        "message": "Stok berhasil diperbarui.", "medicine_id": medicine_id,
        "system_stock": new_system, "physical_stock": new_physical, "status": status_value,
    })))
}

pub async fn medicine_history(State(st): State<Shared>, headers: HeaderMap, Path(medicine_id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    if fetch_medicine(&conn, medicine_id).is_none() {
        return Err(not_found("Obat tidak ditemukan."));
    }
    let mut stmt = conn.prepare("SELECT id, movement_date, stock_before, stock_after, change_type, quantity_change, note FROM inventory_movements WHERE medicine_id = ?1 ORDER BY movement_date DESC LIMIT 50").map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows: Vec<Value> = stmt
        .query_map(params![medicine_id], |r| {
            let date: String = r.get(1)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "date": iso_from_db(&date), "stock_before": r.get::<_, i64>(2)?,
                "stock_after": r.get::<_, i64>(3)?, "change_type": r.get::<_, String>(4)?,
                "quantity_change": r.get::<_, i64>(5)?, "note": r.get::<_, Option<String>>(6)?,
            }))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();
    Ok(Json(Value::Array(rows)))
}

pub fn csv_ok(columns: &[String], rows: &[Vec<Value>], name: &str) -> Response {
    csv_response(columns, rows, name).into_response()
}
