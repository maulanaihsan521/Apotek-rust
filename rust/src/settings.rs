//! Settings, database backup/reset/restore, app-info.
use crate::auth::sensitive;
use crate::export::timestamp;
use crate::util::*;
use axum::extract::{Multipart, Query, State};
use axum::http::HeaderMap;
use axum::Json;
use chrono::{DateTime, NaiveDateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

fn size_label(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn iso_utc(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()
}

fn mtime_iso(path: &Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let dt: DateTime<Utc> = modified.into();
    Some(iso_utc(dt))
}

fn database_info(st: &AppState, conn: &Connection) -> Value {
    let mut sizes: u64 = 0;
    let mut size_bytes = 0u64;
    let db = &st.db_path;
    for p in [db.clone(), std::path::PathBuf::from(format!("{}-wal", db.display()))] {
        if let Ok(md) = std::fs::metadata(&p) {
            size_bytes += md.len();
        }
    }
    sizes = size_bytes;
    let counts = json!({
        "users": conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0)).unwrap_or(0),
        "medicines": conn.query_row("SELECT COUNT(*) FROM medicines", [], |r| r.get::<_, i64>(0)).unwrap_or(0),
        "sales": conn.query_row("SELECT COUNT(*) FROM sales", [], |r| r.get::<_, i64>(0)).unwrap_or(0),
        "weather_days": conn.query_row("SELECT COUNT(*) FROM weather_data", [], |r| r.get::<_, i64>(0)).unwrap_or(0),
        "prediction_runs": conn.query_row("SELECT COUNT(*) FROM prediction_runs", [], |r| r.get::<_, i64>(0)).unwrap_or(0),
    });
    let relative = st.db_path.strip_prefix(&st.root_dir).map(|p| p.display().to_string()).unwrap_or_else(|_| db.display().to_string());
    json!({
        "path": db.display().to_string(),
        "relative_path": relative,
        "size_bytes": sizes,
        "size_label": size_label(sizes),
        "connected": db.exists(),
        "engine": "SQLite",
        "counts": counts,
        "last_modified": mtime_iso(db),
    })
}

fn list_backups(st: &AppState) -> Vec<Value> {
    let mut items: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&st.backup_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("db") {
                if let Ok(md) = std::fs::metadata(&p) {
                    if let Ok(m) = md.modified() { items.push((m, p)); }
                }
            }
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items.into_iter().map(|(m, p)| {
        let size = std::fs::metadata(&p).map(|md| md.len()).unwrap_or(0);
        let dt: DateTime<Utc> = m.into();
        json!({
            "name": p.file_name().and_then(|x| x.to_str()).unwrap_or("").to_string(),
            "path": p.display().to_string(),
            "size_bytes": size,
            "size_label": size_label(size),
            "created_at": iso_utc(dt),
        })
    }).collect()
}

fn sql_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

fn sqlite_backup(conn: &Connection, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() { let _ = std::fs::create_dir_all(parent); }
    conn.execute_batch(&format!("VACUUM INTO {}", sql_quote(target))).map_err(|e| e.to_string())
}

pub async fn get_settings(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let is_admin = user.role.to_lowercase() == "admin";
    let info = database_info(&st, &conn);
    let (database_payload, backup_payload) = if is_admin {
        (info.clone(), json!(list_backups(&st)))
    } else {
        let mut db = serde_json::Map::new();
        for key in ["engine", "size_label", "counts", "last_modified"] {
            if let Some(v) = info.get(key) { db.insert(key.to_string(), v.clone()); }
        }
        (Value::Object(db), json!([]))
    };
    let mut display = get_display_config(&conn).as_object().cloned().unwrap_or_default();
    display.insert("user_theme".into(), json!(user.theme));
    display.insert("user_font_scale".into(), json!(user.font_scale));
    Ok(Json(json!({
        "model": get_model_config(&conn),
        "procurement": get_procurement_config(&conn),
        "display": Value::Object(display),
        "database": database_payload,
        "dataset": get_json(&conn, "data_source", json!({})),
        "backups": backup_payload,
        "app": app_info(),
        "profile": {
            "id": user.id, "username": user.username, "full_name": user.full_name,
            "email": user.email, "role": user.role,
        },
    })))
}

fn validate_model(v: &Value) -> ApiResult<Value> {
    let primary = v.get("primary_model").and_then(|x| x.as_str()).unwrap_or("auto");
    if !["auto", "random_forest", "decision_tree", "linear_regression"].contains(&primary) {
        return Err(unprocessable("primary_model tidak valid."));
    }
    let n_estimators = as_i64(v, "n_estimators", 400);
    let max_depth = as_i64(v, "max_depth", 4);
    let min_samples_leaf = as_i64(v, "min_samples_leaf", 3);
    let random_state = as_i64(v, "random_state", 42);
    let test_ratio = v.get("test_ratio").and_then(|x| x.as_f64()).unwrap_or(0.2);
    let horizon_weeks = as_i64(v, "horizon_weeks", 4);
    if !(10..=1500).contains(&n_estimators) { return Err(unprocessable("n_estimators harus antara 10 dan 1500.")); }
    if !(0..=100).contains(&max_depth) { return Err(unprocessable("max_depth harus antara 0 dan 100.")); }
    if !(1..=50).contains(&min_samples_leaf) { return Err(unprocessable("min_samples_leaf harus antara 1 dan 50.")); }
    if !(0..=1_000_000).contains(&random_state) { return Err(unprocessable("random_state harus antara 0 dan 1000000.")); }
    if !(0.1..=0.4).contains(&test_ratio) { return Err(unprocessable("test_ratio harus antara 0.1 dan 0.4.")); }
    if !(1..=12).contains(&horizon_weeks) { return Err(unprocessable("horizon_weeks harus antara 1 dan 12.")); }
    Ok(json!({
        "primary_model": primary, "n_estimators": n_estimators, "max_depth": max_depth,
        "min_samples_leaf": min_samples_leaf, "random_state": random_state, "test_ratio": test_ratio,
        "horizon_weeks": horizon_weeks,
        "weather_scenario": v.get("weather_scenario").and_then(|x| x.as_str()).unwrap_or("normal_iklim"),
        "n_jobs": as_i64(v, "n_jobs", -1),
    }))
}

pub async fn update_model(State(st): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let model = validate_model(&body)?;
    set_json(&conn, "model_settings", &model);
    log_activity(&conn, Some(admin.id), "settings", "Parameter model diperbarui.", Some("settings"), None);
    Ok(Json(json!({"message": "Parameter model disimpan.", "model": model})))
}

pub async fn update_procurement(State(st): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let lead = as_i64(&body, "lead_time_days", 7);
    let safety = as_i64(&body, "safety_stock_days", 14);
    let review = as_i64(&body, "review_period_days", 7);
    let rounding = as_i64(&body, "rounding_unit", 1);
    let horizon = as_i64(&body, "default_horizon_weeks", 4);
    if !(0..=365).contains(&lead) { return Err(unprocessable("lead_time_days harus antara 0 dan 365.")); }
    if !(0..=365).contains(&safety) { return Err(unprocessable("safety_stock_days harus antara 0 dan 365.")); }
    if !(1..=365).contains(&review) { return Err(unprocessable("review_period_days harus antara 1 dan 365.")); }
    if !(1..=1000).contains(&rounding) { return Err(unprocessable("rounding_unit harus antara 1 dan 1000.")); }
    if !(1..=12).contains(&horizon) { return Err(unprocessable("default_horizon_weeks harus antara 1 dan 12.")); }
    let v = json!({
        "lead_time_days": lead, "safety_stock_days": safety, "review_period_days": review,
        "rounding_unit": rounding, "default_horizon_weeks": horizon,
    });
    set_json(&conn, "procurement_settings", &v);
    log_activity(&conn, Some(admin.id), "settings", "Asumsi pengadaan diperbarui.", Some("settings"), None);
    Ok(Json(json!({"message": "Asumsi pengadaan disimpan.", "procurement": v})))
}

fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(|s| s.to_string())
}

pub async fn update_display(State(st): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let theme = opt_str(&body, "theme");
    let font_scale = opt_str(&body, "font_scale");
    if let Some(t) = &theme {
        if !["light", "dark", "auto"].contains(&t.as_str()) { return Err(unprocessable("theme tidak valid.")); }
        let _ = conn.execute("UPDATE users SET theme = ?1 WHERE id = ?2", params![t, user.id]);
        let mut display = get_display_config(&conn);
        if let Some(obj) = display.as_object_mut() { obj.insert("theme".into(), json!(t)); }
        set_json(&conn, "display_settings", &display);
    }
    if let Some(f) = &font_scale {
        if !["small", "normal", "large"].contains(&f.as_str()) { return Err(unprocessable("font_scale tidak valid.")); }
        let _ = conn.execute("UPDATE users SET font_scale = ?1 WHERE id = ?2", params![f, user.id]);
        let mut display = get_display_config(&conn);
        if let Some(obj) = display.as_object_mut() { obj.insert("font_scale".into(), json!(f)); }
        set_json(&conn, "display_settings", &display);
    }
    let (theme_out, font_out): (String, String) = conn.query_row("SELECT COALESCE(theme,'light'), COALESCE(font_scale,'normal') FROM users WHERE id = ?1", params![user.id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((user.theme.clone(), user.font_scale.clone()));
    Ok(Json(json!({"message": "Preferensi tampilan disimpan.", "theme": theme_out, "font_scale": font_out})))
}

pub async fn update_profile(State(st): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    if let Some(name) = body.get("full_name").and_then(|x| x.as_str()) {
        if !name.trim().is_empty() {
            let _ = conn.execute("UPDATE users SET full_name = ?1 WHERE id = ?2", params![name.trim(), user.id]);
        }
    }
    if let Some(email_val) = body.get("email") {
        let email = email_val.as_str();
        let _ = conn.execute("UPDATE users SET email = ?1 WHERE id = ?2", params![email, user.id]);
    }
    if let Some(t) = body.get("theme").and_then(|x| x.as_str()) {
        if !["light", "dark", "auto"].contains(&t) { return Err(unprocessable("theme tidak valid.")); }
        let _ = conn.execute("UPDATE users SET theme = ?1 WHERE id = ?2", params![t, user.id]);
    }
    if let Some(f) = body.get("font_scale").and_then(|x| x.as_str()) {
        if !["small", "normal", "large"].contains(&f) { return Err(unprocessable("font_scale tidak valid.")); }
        let _ = conn.execute("UPDATE users SET font_scale = ?1 WHERE id = ?2", params![f, user.id]);
    }
    log_activity(&conn, Some(user.id), "account", "Profil pengguna diperbarui.", Some("user"), Some(user.id));
    Ok(Json(json!({"message": "Profil berhasil diperbarui."})))
}

pub async fn backups(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    Ok(Json(json!(list_backups(&st))))
}

pub async fn backup_database(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    sensitive(admin.id, "database_backup")?;
    let _ = std::fs::create_dir_all(&st.backup_dir);
    let name = format!("apotek_pahala_{}.db", timestamp());
    let target = st.backup_dir.join(&name);
    if let Err(e) = sqlite_backup(&conn, &target) {
        return Err(ApiError::new(500, format!("Backup gagal: {e}")));
    }
    log_activity(&conn, Some(admin.id), "backup", &format!("Backup database dibuat: {name}."), Some("database"), None);
    let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    Ok(Json(json!({"message": "Backup berhasil dibuat.", "file": name, "size_label": size_label(size)})))
}

pub async fn reset_database(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    sensitive(admin.id, "database_reset")?;
    let confirm = q.get("confirm").map(|v| v == "true" || v == "1" || v == "True").unwrap_or(false);
    if !confirm {
        return Err(bad("Konfirmasi reset diperlukan. Data tidak dihapus tanpa konfirmasi."));
    }
    let mut backup_name: Option<String> = None;
    if st.db_path.exists() {
        let _ = std::fs::create_dir_all(&st.backup_dir);
        let name = format!("before_reset_{}.db", timestamp());
        let target = st.backup_dir.join(&name);
        if let Err(e) = sqlite_backup(&conn, &target) {
            return Err(ApiError::new(500, format!("Backup pra-reset gagal sehingga reset dibatalkan: {e}")));
        }
        backup_name = Some(name);
    }
    let tables = [
        "procurement_receipt_items", "procurement_receipts", "procurement_items", "procurement_recommendations",
        "prediction_results", "model_evaluations", "prediction_runs", "inventory_movements", "inventory",
        "sales", "weather_data", "medicines", "import_batches", "notifications", "activity_logs",
    ];
    let mut deleted = serde_json::Map::new();
    for t in tables {
        let count = conn.execute(&format!("DELETE FROM {t}"), []).unwrap_or(0);
        deleted.insert(t.to_string(), json!(count));
    }
    log_activity(&conn, Some(admin.id), "database", &format!("Data aplikasi di-reset oleh {}. Backup otomatis: {}", admin.full_name, backup_name.as_deref().unwrap_or("-")), Some("database"), None);
    let _ = conn.execute_batch("VACUUM");
    Ok(Json(json!({
        "message": "Data aplikasi berhasil dikosongkan. Anda dapat menambahkan data dari awal.",
        "backup_before_reset": backup_name,
        "deleted": Value::Object(deleted),
    })))
}

fn validate_restore_file(path: &Path) -> ApiResult<()> {
    let mut header = [0u8; 16];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(path).map_err(|_| bad("Berkas database tidak valid."))?;
        let _ = f.read_exact(&mut header).map_err(|_| bad("Berkas database tidak valid."));
    }
    if &header != b"SQLite format 3\0" {
        return Err(bad("Berkas bukan database SQLite yang valid."));
    }
    let c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| bad(format!("Berkas database tidak dapat dibaca: {e}")))?;
    let check: Option<String> = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).ok();
    if check.as_deref() != Some("ok") {
        return Err(bad("Berkas database rusak (integrity check gagal)."));
    }
    let mut tables = std::collections::HashSet::new();
    if let Ok(mut stmt) = c.prepare("SELECT name FROM sqlite_master WHERE type='table'") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for t in rows.flatten() { tables.insert(t); }
        }
    }
    for need in ["users", "medicines", "sales", "weather_data", "inventory"] {
        if !tables.contains(need) {
            return Err(bad("Berkas bukan database Apotek Pahala yang valid."));
        }
    }
    let columns: [(&str, &[&str]); 3] = [
        ("medicines", &["code", "name"]),
        ("sales", &["sale_date", "quantity", "medicine_id"]),
        ("weather_data", &["weather_date", "temperature"]),
    ];
    for (table, required) in columns {
        let mut actual = std::collections::HashSet::new();
        if let Ok(mut stmt) = c.prepare(&format!("PRAGMA table_info({table})")) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
                for col in rows.flatten() { actual.insert(col); }
            }
        }
        for r in required {
            if !actual.contains(*r) {
                return Err(bad("Skema database tidak cocok dengan versi aplikasi."));
            }
        }
    }
    Ok(())
}

pub async fn restore_database(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>, mut multipart: Multipart) -> ApiResult<Json<Value>> {
    let mut uploaded: Option<(String, Vec<u8>)> = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        let filename = field.file_name().map(|s| s.to_string());
        if field.name() == Some("file") {
            let data = field.bytes().await.map_err(|e| bad(format!("Gagal membaca berkas: {e}")))?;
            uploaded = Some((filename.unwrap_or_default(), data.to_vec()));
            break;
        }
    }
    let mut conn_guard = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn_guard, &headers)?;
    require_admin(&admin)?;
    sensitive(admin.id, "database_restore")?;
    let confirm = q.get("confirm").map(|v| v == "true" || v == "1" || v == "True").unwrap_or(false);
    if !confirm {
        return Err(bad("Konfirmasi restore diperlukan. Centang konfirmasi terlebih dahulu."));
    }
    let (filename, data) = uploaded.ok_or_else(|| bad("Berkas restore wajib diunggah."))?;
    if filename.is_empty() || !filename.to_lowercase().ends_with(".db") {
        return Err(bad("Berkas restore harus berekstensi .db."));
    }
    let max_mb: u64 = std::env::var("APOTEK_MAX_RESTORE_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    if data.len() as u64 > max_mb * 1024 * 1024 {
        return Err(ApiError::new(413, format!("Berkas restore melebihi batas {max_mb} MB.")));
    }
    if data.len() < 4096 {
        return Err(bad("Berkas database tidak valid."));
    }
    let temp_path = std::env::temp_dir().join(format!("apotek_restore_{}.db", uuid::Uuid::new_v4()));
    std::fs::write(&temp_path, &data).map_err(|e| ApiError::new(500, e.to_string()))?;
    let result = (|| -> ApiResult<Json<Value>> {
        validate_restore_file(&temp_path)?;
        let mut backup_name: Option<String> = None;
        if st.db_path.exists() {
            let _ = std::fs::create_dir_all(&st.backup_dir);
            let name = format!("before_restore_{}.db", timestamp());
            let target = st.backup_dir.join(&name);
            if let Err(e) = sqlite_backup(&conn_guard, &target) {
                return Err(ApiError::new(500, format!("Backup pra-restore gagal sehingga restore dibatalkan dan database aktif tidak diubah: {e}")));
            }
            backup_name = Some(name);
        }
        // Close the active connection, swap files, and reopen the restored database.
        let placeholder = Connection::open_in_memory().map_err(|e| ApiError::new(500, e.to_string()))?;
        let old = std::mem::replace(&mut *conn_guard, placeholder);
        drop(old);
        for suffix in ["-wal", "-shm"] {
            let sidecar = std::path::PathBuf::from(format!("{}{}", st.db_path.display(), suffix));
            if sidecar.exists() { let _ = std::fs::remove_file(sidecar); }
        }
        let staging = st.db_path.with_file_name(format!(".{}.restore", st.db_path.file_name().and_then(|x| x.to_str()).unwrap_or("apotek.db")));
        std::fs::copy(&temp_path, &staging).map_err(|e| ApiError::new(500, e.to_string()))?;
        std::fs::rename(&staging, &st.db_path).or_else(|_| std::fs::copy(&staging, &st.db_path).map(|_| ()).and_then(|_| std::fs::remove_file(&staging))).map_err(|e| ApiError::new(500, e.to_string()))?;
        let reopened = open_db(&st.db_path);
        ensure_schema(&reopened);
        let _ = std::mem::replace(&mut *conn_guard, reopened);
        Ok(Json(json!({
            "message": "Database berhasil direstore. Silakan masuk kembali.",
            "backup_before_restore": backup_name,
            "restored_size_bytes": data.len(),
        })))
    })();
    let _ = std::fs::remove_file(&temp_path);
    result
}
