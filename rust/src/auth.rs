//! Authentication, users, activities and notifications endpoints.
use crate::util::*;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::Json;
use chrono::{TimeZone, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// ------------------------- In-memory sliding window rate limiter -------------------------

fn limiter() -> &'static Mutex<HashMap<String, Vec<Instant>>> {
    static L: OnceLock<Mutex<HashMap<String, Vec<Instant>>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

fn env_i64(name: &str, default: i64) -> i64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn retry_after(key: &str, limit: i64, window_secs: f64) -> Option<i64> {
    if limit <= 0 {
        return None;
    }
    let now = Instant::now();
    let mut map = limiter().lock().unwrap();
    let events = map.entry(key.to_string()).or_default();
    let cutoff = now.checked_sub(Duration::from_secs_f64(window_secs));
    if let Some(cutoff) = cutoff {
        events.retain(|t| *t > cutoff);
    }
    if (events.len() as i64) < limit {
        return None;
    }
    let first = events[0];
    let remaining = window_secs - now.duration_since(first).as_secs_f64();
    Some((remaining.floor() as i64 + 1).max(1))
}

fn record_event(key: &str) {
    let mut map = limiter().lock().unwrap();
    map.entry(key.to_string()).or_default().push(Instant::now());
}

fn clear_key(key: &str) {
    limiter().lock().unwrap().remove(key);
}

fn too_many(wait: i64) -> ApiError {
    ApiError::new(
        429,
        format!("Terlalu banyak percobaan. Silakan tunggu {wait} detik lalu coba lagi."),
    )
    .with_header("Retry-After", wait.to_string())
}

fn login_limits() -> (i64, i64, f64) {
    (
        env_i64("APOTEK_LOGIN_MAX_FAILURES", 5),
        env_i64("APOTEK_LOGIN_MAX_FAILURES_PER_IP", 20),
        env_i64("APOTEK_LOGIN_WINDOW_SECONDS", 300) as f64,
    )
}

fn client_ip() -> &'static str {
    "127.0.0.1"
}

fn check_login_allowed(username: &str) -> ApiResult<()> {
    let (per_user, per_ip, window) = login_limits();
    let ip = client_ip();
    let keys = [
        (format!("login-fail:{ip}:{}", username.trim().to_lowercase()), per_user),
        (format!("login-fail-ip:{ip}"), per_ip),
    ];
    for (key, limit) in keys {
        if let Some(wait) = retry_after(&key, limit, window) {
            return Err(too_many(wait));
        }
    }
    Ok(())
}

fn record_login_failure(username: &str) {
    let ip = client_ip();
    record_event(&format!("login-fail:{ip}:{}", username.trim().to_lowercase()));
    record_event(&format!("login-fail-ip:{ip}"));
}

fn clear_login_failures(username: &str) {
    let ip = client_ip();
    clear_key(&format!("login-fail:{ip}:{}", username.trim().to_lowercase()));
}

fn check_sensitive_action(user_id: i64, action: &str) -> ApiResult<()> {
    let limit = env_i64("APOTEK_SENSITIVE_MAX_PER_HOUR", 30);
    let window = env_i64("APOTEK_SENSITIVE_WINDOW_SECONDS", 3600) as f64;
    let key = format!("sensitive:{action}:{user_id}");
    if let Some(wait) = retry_after(&key, limit, window) {
        return Err(too_many(wait));
    }
    record_event(&key);
    Ok(())
}

pub fn sensitive(user_id: i64, action: &str) -> ApiResult<()> {
    check_sensitive_action(user_id, action)
}

fn dummy_hash() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| hash_password("dummy-password-for-timing"))
}

fn issue_token(st: &AppState, username: &str, role: &str, token_version: i64) -> String {
    create_access_token(&st.secret, username, role, token_version)
}

// ------------------------- Auth endpoints -------------------------

pub async fn login(
    State(st): State<Shared>,
    axum::extract::Form(form): axum::extract::Form<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let username = form.get("username").cloned().unwrap_or_default().trim().to_string();
    let password = form.get("password").cloned().unwrap_or_default();
    check_login_allowed(&username)?;
    let conn = st.db.lock().unwrap();
    let row = conn
        .query_row(
            "SELECT u.id, u.username, u.full_name, u.email, COALESCE(r.name,''), u.is_active,
                    COALESCE(u.theme,'light'), COALESCE(u.font_scale,'normal'), COALESCE(u.token_version,0), u.password_hash
             FROM users u LEFT JOIN roles r ON r.id = u.role_id WHERE u.username = ?1",
            params![username],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<bool>>(5)?.unwrap_or(true),
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, String>(9)?,
                ))
            },
        )
        .optional()
        .map_err(|e| ApiError::new(500, e.to_string()))?;
    let hash = row.as_ref().map(|r| r.9.clone()).unwrap_or_else(|| dummy_hash().to_string());
    let password_ok = verify_password(&password, &hash);
    let (id, username_db, full_name, email, role, is_active, theme, font_scale, token_version, _) = match row {
        Some(r) if password_ok => r,
        _ => {
            record_login_failure(&username);
            return Err(unauthorized("Nama pengguna atau password salah."));
        }
    };
    if !is_active {
        record_login_failure(&username);
        return Err(forbidden("Akun Anda dinonaktifkan. Hubungi Admin."));
    }
    clear_login_failures(&username);
    let now = db_now();
    let _ = conn.execute("UPDATE users SET last_login = ?1, updated_at = ?2 WHERE id = ?3", params![now, now, id]);
    log_activity(&conn, Some(id), "login", &format!("{full_name} masuk ke aplikasi."), Some("user"), Some(id));
    let token = issue_token(&st, &username_db, &role, token_version);
    let user = json!({
        "id": id, "username": username_db, "full_name": full_name, "email": email, "role": role,
        "is_active": is_active, "theme": theme, "font_scale": font_scale,
    });
    Ok(Json(json!({"access_token": token, "token_type": "bearer", "user": user})))
}

pub async fn me(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    Ok(Json(user.payload_json()))
}

pub async fn change_password(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let old_password = payload.get("old_password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let new_password = payload.get("new_password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if new_password.len() < 6 || new_password.len() > 128 {
        return Err(unprocessable("String should have at least 6 characters"));
    }
    check_login_allowed(&user.username)?;
    let stored: String = conn
        .query_row("SELECT password_hash FROM users WHERE id = ?1", params![user.id], |r| r.get(0))
        .map_err(|e| ApiError::new(500, e.to_string()))?;
    if !verify_password(&old_password, &stored) {
        record_login_failure(&user.username);
        return Err(bad("Password lama tidak sesuai."));
    }
    if old_password == new_password {
        return Err(bad("Password baru harus berbeda dari password lama."));
    }
    clear_login_failures(&user.username);
    let new_hash = hash_password(&new_password);
    let new_ver = user.token_version + 1;
    let now = db_now();
    let _ = conn.execute(
        "UPDATE users SET password_hash = ?1, token_version = ?2, updated_at = ?3 WHERE id = ?4",
        params![new_hash, new_ver, now, user.id],
    );
    log_activity(&conn, Some(user.id), "account", "Password akun diperbarui.", Some("user"), Some(user.id));
    let token = issue_token(&st, &user.username, &user.role, new_ver);
    Ok(Json(json!({
        "message": "Password berhasil diperbarui. Sesi lain telah dikeluarkan.",
        "access_token": token,
        "token_type": "bearer",
    })))
}

pub async fn logout(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let jti = user.payload.get("jti").and_then(|v| v.as_str()).map(|s| s.to_string());
    if let Some(jti) = jti {
        let expires: Option<String> = user
            .payload
            .get("exp")
            .and_then(|v| v.as_i64())
            .and_then(|ts| Utc.timestamp_opt(ts, 0).single())
            .map(|dt| db_ts(dt.naive_utc()));
        let exists: Option<String> = conn
            .query_row("SELECT jti FROM revoked_tokens WHERE jti = ?1", params![jti], |r| r.get(0))
            .optional()
            .unwrap_or(None);
        if exists.is_none() {
            let _ = conn.execute(
                "INSERT INTO revoked_tokens (jti, user_id, expires_at, revoked_at) VALUES (?1, ?2, ?3, ?4)",
                params![jti, user.id, expires, db_now()],
            );
        }
        let _ = conn.execute(
            "DELETE FROM revoked_tokens WHERE expires_at IS NOT NULL AND expires_at < ?1",
            params![db_now()],
        );
    } else {
        let _ = conn.execute(
            "UPDATE users SET token_version = ?1 WHERE id = ?2",
            params![user.token_version + 1, user.id],
        );
    }
    log_activity(&conn, Some(user.id), "logout", &format!("{} keluar dari aplikasi.", user.full_name), Some("user"), Some(user.id));
    Ok(Json(json!({"message": "Berhasil keluar."})))
}

// ------------------------- Users endpoints -------------------------

fn fetch_user_payload(conn: &rusqlite::Connection, id: i64) -> Option<Value> {
    conn.query_row(
        "SELECT u.id, u.username, u.full_name, u.email, COALESCE(r.name,''), u.is_active,
                COALESCE(u.theme,'light'), COALESCE(u.font_scale,'normal')
         FROM users u LEFT JOIN roles r ON r.id = u.role_id WHERE u.id = ?1",
        params![id],
        |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "username": r.get::<_, String>(1)?,
                "full_name": r.get::<_, String>(2)?,
                "email": r.get::<_, Option<String>>(3)?,
                "role": r.get::<_, String>(4)?,
                "is_active": r.get::<_, Option<bool>>(5)?.unwrap_or(true),
                "theme": r.get::<_, String>(6)?,
                "font_scale": r.get::<_, String>(7)?,
            }))
        },
    )
    .optional()
    .unwrap_or(None)
}

pub async fn list_users(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    require_admin(&user)?;
    let mut stmt = conn
        .prepare(
            "SELECT u.id, u.username, u.full_name, u.email, COALESCE(r.name,''), u.is_active,
                    COALESCE(u.theme,'light'), COALESCE(u.font_scale,'normal')
             FROM users u LEFT JOIN roles r ON r.id = u.role_id ORDER BY u.full_name",
        )
        .map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "username": r.get::<_, String>(1)?,
                "full_name": r.get::<_, String>(2)?,
                "email": r.get::<_, Option<String>>(3)?,
                "role": r.get::<_, String>(4)?,
                "is_active": r.get::<_, Option<bool>>(5)?.unwrap_or(true),
                "theme": r.get::<_, String>(6)?,
                "font_scale": r.get::<_, String>(7)?,
            }))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect::<Vec<_>>();
    Ok(Json(Value::Array(rows)))
}

pub async fn create_user(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> ApiResult<(axum::http::StatusCode, Json<Value>)> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let username = payload.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let full_name = payload.get("full_name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let email = payload.get("email").and_then(|v| v.as_str()).map(|s| s.to_string());
    let password = payload.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let role = payload.get("role").and_then(|v| v.as_str()).unwrap_or("petugas").to_string();
    if username.len() < 3 || username.len() > 60 || full_name.len() < 3 || full_name.len() > 120
        || password.len() < 6 || password.len() > 128 || (role != "admin" && role != "petugas")
    {
        return Err(unprocessable("Data akun tidak valid."));
    }
    let exists: Option<i64> = conn
        .query_row("SELECT id FROM users WHERE username = ?1", params![payload.get("username").and_then(|v| v.as_str()).unwrap_or("")], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    if exists.is_some() {
        return Err(ApiError::new(409, "Nama pengguna sudah digunakan."));
    }
    let role_id: Option<i64> = conn
        .query_row("SELECT id FROM roles WHERE name = ?1", params![role], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    let role_id = role_id.ok_or_else(|| bad("Role tidak valid."))?;
    let now = db_now();
    conn.execute(
        "INSERT INTO users (username, full_name, email, password_hash, role_id, is_active, theme, font_scale, token_version, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 1, 'light', 'normal', 0, ?6, ?6)",
        params![username.trim(), full_name.trim(), email, hash_password(&password), role_id, now],
    )
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            ApiError::new(409, "Data yang Anda kirim bertentangan dengan data yang sudah ada.")
        } else {
            ApiError::new(500, e.to_string())
        }
    })?;
    let new_id = conn.last_insert_rowid();
    log_activity(&conn, Some(admin.id), "user", &format!("Akun {} dibuat.", username.trim()), Some("user"), None);
    let data = fetch_user_payload(&conn, new_id).unwrap_or(Value::Null);
    Ok((axum::http::StatusCode::CREATED, Json(data)))
}

pub async fn update_user(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(user_id): Path<i64>,
    Json(payload): Json<Value>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let existing: Option<(String, Option<i64>, bool)> = conn
        .query_row("SELECT username, role_id, COALESCE(is_active,1) FROM users WHERE id = ?1", params![user_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .unwrap_or(None);
    let (_username, role_id, active) = existing.ok_or_else(|| not_found("Akun tidak ditemukan."))?;
    let _ = role_id;
    if user_id == admin.id && payload.get("is_active").and_then(|v| v.as_bool()) == Some(false) {
        return Err(bad("Anda tidak dapat menonaktifkan akun sendiri."));
    }
    if let Some(v) = payload.get("full_name").and_then(|v| v.as_str()) {
        let _ = conn.execute("UPDATE users SET full_name = ?1 WHERE id = ?2", params![v, user_id]);
    }
    if let Some(v) = payload.get("email") {
        if v.is_null() {
            let _ = conn.execute("UPDATE users SET email = NULL WHERE id = ?1", params![user_id]);
        } else if let Some(s) = v.as_str() {
            let _ = conn.execute("UPDATE users SET email = ?1 WHERE id = ?2", params![s, user_id]);
        }
    }
    if let Some(role) = payload.get("role").and_then(|v| v.as_str()) {
        let rid: Option<i64> = conn
            .query_row("SELECT id FROM roles WHERE name = ?1", params![role], |r| r.get(0))
            .optional()
            .unwrap_or(None);
        let rid = rid.ok_or_else(|| bad("Role tidak valid."))?;
        let _ = conn.execute("UPDATE users SET role_id = ?1 WHERE id = ?2", params![rid, user_id]);
    }
    let mut new_active = active;
    if let Some(v) = payload.get("is_active").and_then(|v| v.as_bool()) {
        new_active = v;
        let _ = conn.execute("UPDATE users SET is_active = ?1 WHERE id = ?2", params![v as i64, user_id]);
    }
    let password = payload.get("password").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    if let Some(pw) = password {
        let _ = conn.execute("UPDATE users SET password_hash = ?1 WHERE id = ?2", params![hash_password(pw), user_id]);
    }
    if password.is_some() || !new_active {
        let _ = conn.execute(
            "UPDATE users SET token_version = COALESCE(token_version,0) + 1 WHERE id = ?1",
            params![user_id],
        );
    }
    let _ = conn.execute("UPDATE users SET updated_at = ?1 WHERE id = ?2", params![db_now(), user_id]);
    let username: String = conn
        .query_row("SELECT username FROM users WHERE id = ?1", params![user_id], |r| r.get(0))
        .unwrap_or_default();
    log_activity(&conn, Some(admin.id), "user", &format!("Akun {username} diperbarui."), Some("user"), Some(user_id));
    Ok(Json(fetch_user_payload(&conn, user_id).unwrap_or(Value::Null)))
}

pub async fn deactivate_user(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(user_id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    let username: Option<String> = conn
        .query_row("SELECT username FROM users WHERE id = ?1", params![user_id], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    let username = username.ok_or_else(|| not_found("Akun tidak ditemukan."))?;
    if user_id == admin.id {
        return Err(bad("Anda tidak dapat menonaktifkan akun sendiri."));
    }
    let _ = conn.execute(
        "UPDATE users SET is_active = 0, token_version = COALESCE(token_version,0) + 1, updated_at = ?1 WHERE id = ?2",
        params![db_now(), user_id],
    );
    log_activity(&conn, Some(admin.id), "user", &format!("Akun {username} dinonaktifkan."), Some("user"), Some(user_id));
    Ok(Json(json!({"message": "Akun berhasil dinonaktifkan."})))
}

// ------------------------- Activities & notifications -------------------------

pub async fn activities(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let activity_type = q.get("activity_type").cloned().unwrap_or_default();
    let page: i64 = q.get("page").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let page_size: i64 = q.get("page_size").and_then(|v| v.parse().ok()).unwrap_or(20).clamp(1, 100);
    let total: i64 = if activity_type.is_empty() {
        conn.query_row("SELECT COUNT(*) FROM activity_logs", [], |r| r.get(0)).unwrap_or(0)
    } else {
        conn.query_row(
            "SELECT COUNT(*) FROM activity_logs WHERE activity_type = ?1",
            params![activity_type],
            |r| r.get(0),
        )
        .unwrap_or(0)
    };
    let sql = "SELECT a.id, a.activity_type, a.description, a.object_type, a.object_id,
                      COALESCE(u.full_name, 'Sistem'), a.created_at
               FROM activity_logs a LEFT JOIN users u ON u.id = a.user_id
               {where} ORDER BY a.created_at DESC LIMIT ?1 OFFSET ?2";
    let where_clause = if activity_type.is_empty() { "" } else { "WHERE a.activity_type = ?3" };
    let sql = sql.replace("{where}", where_clause);
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let mapper = |r: &rusqlite::Row| -> rusqlite::Result<Value> {
        let created: String = r.get(6)?;
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "type": r.get::<_, String>(1)?,
            "description": r.get::<_, String>(2)?,
            "object_type": r.get::<_, Option<String>>(3)?,
            "object_id": r.get::<_, Option<i64>>(4)?,
            "user": r.get::<_, String>(5)?,
            "created_at": iso_from_db(&created),
        }))
    };
    let items: Vec<Value> = if activity_type.is_empty() {
        stmt.query_map(params![page_size, (page - 1) * page_size], mapper)
            .map_err(|e| ApiError::new(500, e.to_string()))?
            .flatten()
            .collect()
    } else {
        stmt.query_map(params![page_size, (page - 1) * page_size, activity_type], mapper)
            .map_err(|e| ApiError::new(500, e.to_string()))?
            .flatten()
            .collect()
    };
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
        "pages": ((total + page_size - 1) / page_size).max(1),
    })))
}

pub async fn notifications(
    State(st): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let unread_only = q.get("unread_only").map(|v| v == "true" || v == "1").unwrap_or(false);
    let limit: i64 = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(30).clamp(1, 100);
    let sql = format!(
        "SELECT id, category, title, message, level, is_read, created_at FROM notifications {} ORDER BY created_at DESC LIMIT ?1",
        if unread_only { "WHERE is_read = 0" } else { "" }
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let items: Vec<Value> = stmt
        .query_map(params![limit], |r| {
            let created: String = r.get(6)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "category": r.get::<_, String>(1)?,
                "title": r.get::<_, String>(2)?,
                "message": r.get::<_, String>(3)?,
                "level": r.get::<_, String>(4)?,
                "is_read": r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                "created_at": iso_from_db(&created),
            }))
        })
        .map_err(|e| ApiError::new(500, e.to_string()))?
        .flatten()
        .collect();
    let unread: i64 = conn
        .query_row("SELECT COUNT(*) FROM notifications WHERE is_read = 0", [], |r| r.get(0))
        .unwrap_or(0);
    Ok(Json(json!({"unread": unread, "items": items})))
}

pub async fn mark_read(
    State(st): State<Shared>,
    headers: HeaderMap,
    Path(notification_id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let exists: Option<i64> = conn
        .query_row("SELECT id FROM notifications WHERE id = ?1", params![notification_id], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    if exists.is_none() {
        return Err(not_found("Notifikasi tidak ditemukan."));
    }
    let _ = conn.execute("UPDATE notifications SET is_read = 1 WHERE id = ?1", params![notification_id]);
    Ok(Json(json!({"message": "Notifikasi ditandai dibaca."})))
}

pub async fn mark_all(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let _ = conn.execute("UPDATE notifications SET is_read = 1 WHERE is_read = 0", []);
    Ok(Json(json!({"message": "Semua notifikasi ditandai dibaca."})))
}
