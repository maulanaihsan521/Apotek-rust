//! Core utilities for the Rust port of Apotek Pahala: config, database schema,
//! time formatting, API errors, password hashing, JWT, and shared helpers.
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Utc};
use hmac::{Hmac, Mac};
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const APP_NAME: &str = "Apotek Pahala";
pub const APP_SUBTITLE: &str = "Pharmacy Intelligence";
pub const APP_VERSION: &str = "2.1.3";
pub const APP_YEAR: &str = "2026";
pub const DEVELOPER: &str = "Tim Capstone Design - Sistem Informasi, Universitas Telekom";
pub const DATA_LABEL: &str = "AKTUAL";
pub const DATA_SOURCE_NOTE: &str = "Permintaan historis berasal dari transaksi penjualan harian aktual Apotek Pahala (kasir), diagregasi per pekan Senin untuk pemodelan. Stok awal berasal dari opname terakhir.";
const PBKDF2_ITERATIONS: u32 = 210_000;

pub struct AppState {
    pub db: Mutex<Connection>,
    pub storage_dir: PathBuf,
    pub db_path: PathBuf,
    pub backup_dir: PathBuf,
    pub upload_dir: PathBuf,
    pub root_dir: PathBuf,
    pub secret: String,
    pub model_dir: PathBuf,
}

pub type Shared = Arc<AppState>;

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub detail: String,
    pub headers: Vec<(&'static str, String)>,
}

impl ApiError {
    pub fn new(status: u16, detail: impl Into<String>) -> Self {
        ApiError { status, detail: detail.into(), headers: vec![] }
    }
    pub fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(json!({"detail": self.detail})),
        )
            .into_response();
        for (k, v) in self.headers {
            if let Ok(val) = axum::http::HeaderValue::from_str(&v) {
                resp.headers_mut().insert(axum::http::HeaderName::from_static(
                    match k {
                        "WWW-Authenticate" => "www-authenticate",
                        "Retry-After" => "retry-after",
                        _ => "x-extra",
                    },
                ), val);
            }
        }
        resp
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub fn bad(msg: impl Into<String>) -> ApiError { ApiError::new(400, msg) }
pub fn unauthorized(msg: &str) -> ApiError {
    ApiError::new(401, msg).with_header("WWW-Authenticate", "Bearer")
}
pub fn forbidden(msg: &str) -> ApiError { ApiError::new(403, msg) }
pub fn not_found(msg: &str) -> ApiError { ApiError::new(404, msg) }
pub fn unprocessable(msg: impl Into<String>) -> ApiError { ApiError::new(422, msg) }

pub fn now_naive() -> NaiveDateTime { Utc::now().naive_utc() }

/// SQLAlchemy/SQLite timestamp text: `YYYY-MM-DD HH:MM:SS.ffffff`.
pub fn db_ts(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%d %H:%M:%S%.6f").to_string()
}

pub fn db_now() -> String { db_ts(now_naive()) }

/// ISO text used by API responses for datetimes: `YYYY-MM-DDTHH:MM:SS.ffffff`.
pub fn iso_from_db(s: &str) -> String {
    let t = s.replacen(' ', "T", 1);
    // Pad fractional seconds to 6 digits like Python isoformat does.
    if let Some(dot) = t.rfind('.') {
        let frac = &t[dot + 1..];
        let digits = frac.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && digits < 6 {
            return format!("{}{}", t, "0".repeat(6 - digits));
        }
    } else if t.len() >= 19 {
        return format!("{}.000000", t);
    }
    t
}

pub fn today() -> NaiveDate { now_naive().date() }

/// Python-like round: half to even.
pub fn py_round(x: f64, digits: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let m = 10f64.powi(digits);
    let y = x * m;
    let r = y.round();
    let adjusted = if (y - r).abs() == 0.5 && (r as i64) % 2 != 0 { r - y.signum() } else { r };
    adjusted / m
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

pub fn monday(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

pub fn config_from_env() -> AppState {
    let root = std::env::var("APOTEK_ROOT_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        // Find the project root (the folder that holds storage/, backend/, mobile-web/).
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(cwd) = std::env::current_dir() { candidates.push(cwd); }
        if let Ok(exe) = std::env::current_exe() {
            let mut cur = exe.parent().map(|p| p.to_path_buf());
            for _ in 0..6 {
                if let Some(dir) = cur { let next = dir.parent().map(|p| p.to_path_buf()); candidates.push(dir); cur = next; } else { break; }
            }
        }
        for c in &candidates {
            if c.join("storage").exists() && (c.join("mobile-web").exists() || c.join("backend").exists()) { return c.clone(); }
        }
        for c in &candidates {
            if c.join("storage").exists() || c.join("mobile-web").exists() { return c.clone(); }
        }
        candidates.first().cloned().unwrap_or_else(|| PathBuf::from("."))
    });
    let storage = std::env::var("APOTEK_STORAGE_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("storage"));
    let model_dir = std::env::var("APOTEK_MODEL_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("models"));
    let backup_dir = std::env::var("APOTEK_BACKUP_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("backups"));
    let db_path = std::env::var("APOTEK_DB_PATH").map(PathBuf::from).unwrap_or_else(|_| storage.join("apotek_pahala.db"));
    let upload_dir = storage.join("uploads");
    for d in [&storage, &model_dir, &backup_dir, &upload_dir] {
        let _ = std::fs::create_dir_all(d);
    }
    let secret = load_secret(&storage);
    AppState {
        db: Mutex::new(open_db(&db_path)),
        storage_dir: storage,
        db_path,
        backup_dir,
        upload_dir,
        root_dir: root,
        secret,
        model_dir,
    }
}

fn load_secret(storage: &Path) -> String {
    for name in ["APOTEK_SECRET_KEY", "SECRET_KEY"] {
        if let Ok(v) = std::env::var(name) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return v;
            }
        }
    }
    let file = storage.join("secret.key");
    if let Ok(existing) = std::fs::read_to_string(&file) {
        let existing = existing.trim().to_string();
        if !existing.is_empty() {
            return existing;
        }
    }
    let mut bytes = [0u8; 48];
    rand::thread_rng().fill_bytes(&mut bytes);
    let value = URL_SAFE_NO_PAD.encode(bytes);
    let _ = std::fs::write(&file, &value);
    value
}

pub fn open_db(path: &Path) -> Connection {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path).expect("open sqlite database");
    let _ = conn.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=30000;",
    );
    conn
}

pub fn ensure_schema(conn: &Connection) {
    conn.execute_batch(
        r#"
CREATE TABLE IF NOT EXISTS roles (
  id INTEGER NOT NULL PRIMARY KEY,
  name VARCHAR(30) NOT NULL UNIQUE,
  description VARCHAR(200)
);
CREATE TABLE IF NOT EXISTS users (
  id INTEGER NOT NULL PRIMARY KEY,
  username VARCHAR(60) NOT NULL UNIQUE,
  full_name VARCHAR(120) NOT NULL,
  email VARCHAR(150) UNIQUE,
  password_hash VARCHAR(255) NOT NULL,
  role_id INTEGER NOT NULL REFERENCES roles(id),
  is_active BOOLEAN DEFAULT 1,
  theme VARCHAR(20) DEFAULT 'light',
  font_scale VARCHAR(20) DEFAULT 'normal',
  last_login DATETIME,
  token_version INTEGER DEFAULT 0,
  created_at DATETIME,
  updated_at DATETIME
);
CREATE TABLE IF NOT EXISTS medicines (
  id INTEGER NOT NULL PRIMARY KEY,
  code VARCHAR(30) NOT NULL UNIQUE,
  name VARCHAR(150) NOT NULL,
  category VARCHAR(80) DEFAULT 'Umum',
  unit VARCHAR(30) DEFAULT 'Strip',
  price FLOAT DEFAULT 0,
  cost_price FLOAT DEFAULT 0,
  min_stock INTEGER DEFAULT 0,
  safety_stock INTEGER DEFAULT 0,
  avg_weekly_demand FLOAT DEFAULT 0,
  stock_thresholds_auto BOOLEAN DEFAULT 1,
  lead_time_days INTEGER DEFAULT 7,
  purchase_unit VARCHAR(30) DEFAULT 'Strip',
  is_priority BOOLEAN DEFAULT 0,
  is_demo BOOLEAN DEFAULT 0,
  is_active BOOLEAN DEFAULT 1,
  created_at DATETIME,
  updated_at DATETIME
);
CREATE TABLE IF NOT EXISTS sales (
  id INTEGER NOT NULL PRIMARY KEY,
  transaction_code VARCHAR(50) NOT NULL,
  sale_date DATE NOT NULL,
  medicine_id INTEGER NOT NULL REFERENCES medicines(id),
  quantity INTEGER NOT NULL,
  unit_price FLOAT NOT NULL,
  total_price FLOAT NOT NULL,
  is_demo BOOLEAN DEFAULT 0,
  source VARCHAR(30) DEFAULT 'manual',
  created_by INTEGER REFERENCES users(id),
  created_at DATETIME,
  CONSTRAINT uq_sale_txn_medicine UNIQUE (transaction_code, medicine_id)
);
CREATE TABLE IF NOT EXISTS weather_data (
  id INTEGER NOT NULL PRIMARY KEY,
  weather_date DATE NOT NULL UNIQUE,
  temperature FLOAT NOT NULL,
  rainfall FLOAT DEFAULT 0,
  humidity FLOAT NOT NULL,
  source VARCHAR(80) DEFAULT 'NASA POWER MERRA-2',
  is_demo BOOLEAN DEFAULT 0,
  updated_at DATETIME
);
CREATE TABLE IF NOT EXISTS inventory (
  id INTEGER NOT NULL PRIMARY KEY,
  medicine_id INTEGER NOT NULL UNIQUE REFERENCES medicines(id),
  system_stock INTEGER DEFAULT 0,
  physical_stock INTEGER DEFAULT 0,
  last_opname_date DATE,
  updated_at DATETIME
);
CREATE TABLE IF NOT EXISTS inventory_movements (
  id INTEGER NOT NULL PRIMARY KEY,
  medicine_id INTEGER NOT NULL REFERENCES medicines(id),
  movement_date DATETIME,
  stock_before INTEGER NOT NULL,
  stock_after INTEGER NOT NULL,
  change_type VARCHAR(30) NOT NULL,
  quantity_change INTEGER NOT NULL,
  user_id INTEGER REFERENCES users(id),
  note VARCHAR(300)
);
CREATE TABLE IF NOT EXISTS prediction_runs (
  id INTEGER NOT NULL PRIMARY KEY,
  medicine_id INTEGER NOT NULL REFERENCES medicines(id),
  model_name VARCHAR(50) DEFAULT 'random_forest',
  horizon_weeks INTEGER DEFAULT 4,
  start_date DATE NOT NULL,
  train_start DATE,
  train_end DATE,
  status VARCHAR(20) DEFAULT 'completed',
  params_json TEXT,
  metrics_json TEXT,
  feature_importance_json TEXT,
  dataset_version VARCHAR(40) DEFAULT 'real-v1',
  is_demo BOOLEAN DEFAULT 0,
  created_by INTEGER REFERENCES users(id),
  created_at DATETIME
);
CREATE TABLE IF NOT EXISTS prediction_results (
  id INTEGER NOT NULL PRIMARY KEY,
  run_id INTEGER NOT NULL REFERENCES prediction_runs(id),
  kind VARCHAR(20) DEFAULT 'forecast',
  week_number INTEGER NOT NULL,
  target_date DATE NOT NULL,
  predicted_value FLOAT NOT NULL,
  actual_value FLOAT,
  lower_bound FLOAT,
  upper_bound FLOAT,
  CONSTRAINT uq_pred_result UNIQUE (run_id, kind, week_number)
);
CREATE TABLE IF NOT EXISTS model_evaluations (
  id INTEGER NOT NULL PRIMARY KEY,
  medicine_id INTEGER NOT NULL REFERENCES medicines(id),
  model_name VARCHAR(50) NOT NULL,
  mae FLOAT,
  rmse FLOAT,
  mape FLOAT,
  wape FLOAT,
  train_size INTEGER DEFAULT 0,
  test_size INTEGER DEFAULT 0,
  mape_zero_actual INTEGER DEFAULT 0,
  params_json TEXT,
  feature_importance_json TEXT,
  trained_at DATETIME,
  dataset_version VARCHAR(40) DEFAULT 'real-v1',
  is_demo BOOLEAN DEFAULT 0,
  CONSTRAINT uq_eval_medicine_model UNIQUE (medicine_id, model_name)
);
CREATE TABLE IF NOT EXISTS procurement_recommendations (
  id INTEGER NOT NULL PRIMARY KEY,
  code VARCHAR(40) NOT NULL UNIQUE,
  period_weeks INTEGER DEFAULT 4,
  status VARCHAR(20) DEFAULT 'draft',
  total_estimated_cost FLOAT DEFAULT 0,
  assumptions_json TEXT,
  notes VARCHAR(300),
  created_by INTEGER REFERENCES users(id),
  received_at DATETIME,
  received_by INTEGER REFERENCES users(id),
  created_at DATETIME,
  updated_at DATETIME
);
CREATE TABLE IF NOT EXISTS procurement_items (
  id INTEGER NOT NULL PRIMARY KEY,
  recommendation_id INTEGER NOT NULL REFERENCES procurement_recommendations(id),
  medicine_id INTEGER NOT NULL REFERENCES medicines(id),
  current_stock INTEGER DEFAULT 0,
  predicted_demand FLOAT DEFAULT 0,
  safety_stock INTEGER DEFAULT 0,
  min_stock INTEGER DEFAULT 0,
  recommended_qty INTEGER DEFAULT 0,
  final_qty INTEGER DEFAULT 0,
  unit_price FLOAT DEFAULT 0,
  urgency VARCHAR(20) DEFAULT 'rendah',
  reason VARCHAR(400),
  adjustment_reason VARCHAR(400),
  received_qty INTEGER DEFAULT 0,
  CONSTRAINT uq_proc_med UNIQUE (recommendation_id, medicine_id)
);
CREATE TABLE IF NOT EXISTS procurement_receipts (
  id INTEGER NOT NULL PRIMARY KEY,
  code VARCHAR(60) NOT NULL UNIQUE,
  recommendation_id INTEGER NOT NULL REFERENCES procurement_recommendations(id),
  received_at DATETIME,
  received_by INTEGER REFERENCES users(id),
  note VARCHAR(300),
  total_quantity INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS procurement_receipt_items (
  id INTEGER NOT NULL PRIMARY KEY,
  receipt_id INTEGER NOT NULL REFERENCES procurement_receipts(id),
  item_id INTEGER NOT NULL REFERENCES procurement_items(id),
  medicine_id INTEGER NOT NULL REFERENCES medicines(id),
  quantity INTEGER NOT NULL,
  stock_before INTEGER DEFAULT 0,
  stock_after INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS application_settings (
  key VARCHAR(80) NOT NULL PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at DATETIME
);
CREATE TABLE IF NOT EXISTS activity_logs (
  id INTEGER NOT NULL PRIMARY KEY,
  user_id INTEGER REFERENCES users(id),
  activity_type VARCHAR(50) NOT NULL,
  object_type VARCHAR(50),
  object_id INTEGER,
  description VARCHAR(400) NOT NULL,
  created_at DATETIME
);
CREATE TABLE IF NOT EXISTS notifications (
  id INTEGER NOT NULL PRIMARY KEY,
  user_id INTEGER REFERENCES users(id),
  category VARCHAR(40) NOT NULL,
  title VARCHAR(150) NOT NULL,
  message VARCHAR(400) NOT NULL,
  level VARCHAR(20) DEFAULT 'info',
  is_read BOOLEAN DEFAULT 0,
  created_at DATETIME
);
CREATE TABLE IF NOT EXISTS import_batches (
  id INTEGER NOT NULL PRIMARY KEY,
  batch_code VARCHAR(50) UNIQUE,
  import_type VARCHAR(30),
  file_name VARCHAR(200),
  total_rows INTEGER DEFAULT 0,
  inserted_rows INTEGER DEFAULT 0,
  skipped_rows INTEGER DEFAULT 0,
  errors_json TEXT,
  user_id INTEGER REFERENCES users(id),
  created_at DATETIME
);
CREATE TABLE IF NOT EXISTS revoked_tokens (
  jti VARCHAR(64) NOT NULL PRIMARY KEY,
  user_id INTEGER REFERENCES users(id),
  expires_at DATETIME,
  revoked_at DATETIME
);
"#,
    )
    .expect("create schema");
    // Additive migrations for old databases.
    let additions: [(&str, &str, &str); 6] = [
        ("medicines", "cost_price", "FLOAT DEFAULT 0"),
        ("medicines", "avg_weekly_demand", "FLOAT DEFAULT 0"),
        ("medicines", "stock_thresholds_auto", "BOOLEAN DEFAULT 1"),
        ("model_evaluations", "wape", "FLOAT"),
        ("users", "token_version", "INTEGER DEFAULT 0"),
        ("procurement_items", "received_qty", "INTEGER DEFAULT 0"),
    ];
    for (table, column, ddl) in additions {
        let mut cols = std::collections::HashSet::new();
        if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
                for r in rows.flatten() {
                    cols.insert(r);
                }
            }
        }
        if !cols.is_empty() && !cols.contains(column) {
            let _ = conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl}"), []);
        }
    }
}

// ------------------------- Security helpers -------------------------

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, PBKDF2_ITERATIONS, &mut out);
    format!(
        "pbkdf2_sha256${}${}${}",
        PBKDF2_ITERATIONS,
        STANDARD.encode(salt),
        STANDARD.encode(out)
    )
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2_sha256" {
        return false;
    }
    let iterations: u32 = match parts[1].parse() {
        Ok(v) => v,
        Err(_) => return false,
    };
    let salt = match STANDARD.decode(parts[2]) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let expected = match STANDARD.decode(parts[3]) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let mut out = vec![0u8; expected.len()];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iterations, &mut out);
    // constant-time comparison
    if out.len() != expected.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in out.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

pub fn create_access_token(secret: &str, subject: &str, role: &str, token_version: i64) -> String {
    let minutes: i64 = std::env::var("ACCESS_TOKEN_EXPIRE_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(720);
    let now = Utc::now().timestamp();
    let mut jti = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut jti);
    let payload = json!({
        "sub": subject,
        "role": role,
        "jti": hex(&jti),
        "ver": token_version,
        "iat": now,
        "exp": now + minutes * 60,
    });
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
    let signing_input = format!("{header}.{body}");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(signing_input.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{sig}")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn decode_token(secret: &str, token: &str) -> Option<Value> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(format!("{}.{}", parts[0], parts[1]).as_bytes());
    let expected = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    if expected != parts[2] {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(parts[1]).ok()?;
    let payload: Value = serde_json::from_slice(&raw).ok()?;
    let exp = payload.get("exp").and_then(|v| v.as_i64())?;
    if exp < Utc::now().timestamp() {
        return None;
    }
    Some(payload)
}

pub struct AuthUser {
    pub id: i64,
    pub username: String,
    pub full_name: String,
    pub email: Option<String>,
    pub role: String,
    pub is_active: bool,
    pub theme: String,
    pub font_scale: String,
    pub token_version: i64,
    pub payload: Value,
}

impl AuthUser {
    pub fn payload_json(&self) -> Value {
        json!({
            "id": self.id,
            "username": self.username,
            "full_name": self.full_name,
            "email": self.email,
            "role": self.role,
            "is_active": self.is_active,
            "theme": self.theme,
            "font_scale": self.font_scale,
        })
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let h = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    if let Some(rest) = h.strip_prefix("Bearer ").or_else(|| h.strip_prefix("bearer ")) {
        Some(rest.trim().to_string())
    } else {
        None
    }
}

/// Authenticate the request. Returns 401 when missing/invalid, matching deps.py.
pub fn auth_user(st: &AppState, conn: &Connection, headers: &HeaderMap) -> ApiResult<AuthUser> {
    let msg = "Sesi Anda telah berakhir. Silakan masuk kembali.";
    let token = bearer(headers).ok_or_else(|| unauthorized(msg))?;
    let payload = decode_token(&st.secret, &token).ok_or_else(|| unauthorized(msg))?;
    let username = payload.get("sub").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if username.is_empty() {
        return Err(unauthorized(msg));
    }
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
    let (id, username, full_name, email, role, is_active, theme, font_scale, token_version, stored_hash) =
        row.ok_or_else(|| unauthorized(msg))?;
    // Keep timing uniform like the original: if password hash is unreadable, treat as 401.
    if stored_hash.is_empty() || !is_active {
        return Err(unauthorized(msg));
    }
    let ver = payload.get("ver").and_then(|v| v.as_i64()).unwrap_or(0);
    if ver != token_version {
        return Err(unauthorized(msg));
    }
    if let Some(jti) = payload.get("jti").and_then(|v| v.as_str()) {
        let revoked: Option<i64> = conn
            .query_row("SELECT user_id FROM revoked_tokens WHERE jti = ?1", params![jti], |r| r.get(0))
            .optional()
            .map_err(|e| ApiError::new(500, e.to_string()))?;
        if revoked.is_some() {
            return Err(unauthorized(msg));
        }
    }
    Ok(AuthUser { id, username, full_name, email, role, is_active, theme, font_scale, token_version, payload })
}

pub fn require_admin(user: &AuthUser) -> ApiResult<()> {
    if user.role != "admin" {
        return Err(forbidden("Akses ditolak. Fitur ini hanya tersedia untuk Admin."));
    }
    Ok(())
}

// ------------------------- Activity & notifications -------------------------

pub fn log_activity(
    conn: &Connection,
    user_id: Option<i64>,
    activity_type: &str,
    description: &str,
    object_type: Option<&str>,
    object_id: Option<i64>,
) {
    let _ = conn.execute(
        "INSERT INTO activity_logs (user_id, activity_type, object_type, object_id, description, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![user_id, activity_type, object_type, object_id, description, db_now()],
    );
}

pub fn notify(conn: &Connection, category: &str, title: &str, message: &str, level: &str, user_id: Option<i64>) {
    let _ = conn.execute(
        "INSERT INTO notifications (user_id, category, title, message, level, is_read, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
        params![user_id, category, title, message, level, db_now()],
    );
}

// ------------------------- Settings helpers -------------------------

pub fn default_model_settings() -> Value {
    json!({
        "primary_model": "auto",
        "n_estimators": 400,
        "max_depth": 4,
        "min_samples_leaf": 3,
        "random_state": 42,
        "test_ratio": 0.2,
        "horizon_weeks": 4,
        "weather_scenario": "normal_iklim",
        "n_jobs": 2,
    })
}

pub fn default_procurement_settings() -> Value {
    json!({
        "lead_time_days": 7,
        "safety_stock_days": 14,
        "review_period_days": 7,
        "rounding_unit": 1,
        "default_horizon_weeks": 4,
    })
}

pub fn get_json(conn: &Connection, key: &str, default: Value) -> Value {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM application_settings WHERE key = ?1", params![key], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    if let Some(raw) = raw {
        if let Ok(Value::Object(extra)) = serde_json::from_str::<Value>(&raw) {
            let mut base = default.as_object().cloned().unwrap_or_default();
            for (k, v) in extra {
                base.insert(k, v);
            }
            return Value::Object(base);
        }
    }
    default
}

pub fn set_json(conn: &Connection, key: &str, value: &Value) {
    let payload = value.to_string();
    let exists: Option<String> = conn
        .query_row("SELECT key FROM application_settings WHERE key = ?1", params![key], |r| r.get(0))
        .optional()
        .unwrap_or(None);
    if exists.is_some() {
        let _ = conn.execute(
            "UPDATE application_settings SET value = ?1, updated_at = ?2 WHERE key = ?3",
            params![payload, db_now(), key],
        );
    } else {
        let _ = conn.execute(
            "INSERT INTO application_settings (key, value, updated_at) VALUES (?1, ?2, ?3)",
            params![key, payload, db_now()],
        );
    }
}

pub fn get_model_config(conn: &Connection) -> Value {
    get_json(conn, "model_settings", default_model_settings())
}

pub fn get_procurement_config(conn: &Connection) -> Value {
    get_json(conn, "procurement_settings", default_procurement_settings())
}

pub fn get_display_config(conn: &Connection) -> Value {
    get_json(
        conn,
        "display_settings",
        json!({"theme": "light", "font_scale": "normal", "chart_preference": "line"}),
    )
}

pub fn app_info() -> Value {
    json!({
        "name": APP_NAME,
        "subtitle": APP_SUBTITLE,
        "tagline": "Solusi Analitik untuk Persediaan Obat yang Lebih Tepat",
        "version": APP_VERSION,
        "year": APP_YEAR,
        "developer": DEVELOPER,
        "technology": [
            "Python", "FastAPI", "SQLAlchemy", "SQLite",
            "Qt (PySide) desktop", "React + TypeScript + Tailwind (mobile web)",
            "scikit-learn (Random Forest, Decision Tree, Linear Regression)", "Recharts", "ReportLab", "OpenPyXL"
        ],
        "roles": ["Admin", "Petugas"],
        "modules": [
            "Ringkasan Dashboard", "Prediksi Permintaan", "Data Penjualan", "Data Cuaca",
            "Manajemen Stok", "Rekomendasi Pengadaan", "Laporan", "Pengaturan"
        ],
    })
}

/// Round like Python's `round(x)`: banker's rounding to integer, as f64.
pub fn round0(x: f64) -> f64 {
    py_round(x, 0)
}

pub fn as_f64(v: &Value, key: &str, default: f64) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(default)
}

pub fn as_i64(v: &Value, key: &str, default: i64) -> i64 {
    v.get(key)
        .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
        .unwrap_or(default)
}
