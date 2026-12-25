//! HTTP client and local preferences for the Rust desktop app (port of core/api.py).
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

pub const DEFAULT_API_BASE: &str = "http://127.0.0.1:8000/api";

#[derive(Clone, Debug)]
pub struct ApiError {
    pub message: String,
    pub status: Option<u16>,
}

impl ApiError {
    pub fn new(message: impl Into<String>, status: Option<u16>) -> Self {
        ApiError { message: message.into(), status }
    }
}

#[derive(Clone)]
pub struct ApiClient {
    pub base_url: String,
    pub token: String,
}

fn detail_message(payload: &Value) -> String {
    match payload.get("detail") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.get("msg").and_then(|m| m.as_str()).map(|m| m.to_string()))
            .collect::<Vec<_>>()
            .join("; "),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn parse_disposition(header: Option<&str>, fallback: &str) -> String {
    let Some(h) = header else { return fallback.to_string() };
    let lower = h.to_lowercase();
    if let Some(pos) = lower.find("filename=") {
        let mut val = h[pos + 9..].trim().to_string();
        if let Some(stripped) = val.strip_prefix('"') {
            if let Some(end) = stripped.find('"') {
                val = stripped[..end].to_string();
            }
        } else if let Some(end) = val.find(';') {
            val = val[..end].trim().to_string();
        }
        if !val.is_empty() {
            return val;
        }
    }
    fallback.to_string()
}

impl ApiClient {
    pub fn new(base_url: &str, token: &str) -> Self {
        ApiClient { base_url: base_url.trim_end_matches('/').to_string(), token: token.to_string() }
    }

    pub fn server_root(&self) -> String {
        if let Some(stripped) = self.base_url.strip_suffix("/api") {
            stripped.to_string()
        } else {
            self.base_url.clone()
        }
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            return path.to_string();
        }
        if path == "/health" {
            return format!("{}/health", self.server_root());
        }
        let p = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
        if p.starts_with("/api/") {
            format!("{}{}", self.server_root(), p)
        } else {
            format!("{}{}", self.base_url, p)
        }
    }

    fn agent(timeout_secs: u64) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(2500))
            .timeout(Duration::from_secs(timeout_secs))
            .build()
    }

    fn handle_response(resp: ureq::Response, fallback_name: &str) -> Result<(Vec<u8>, String), ApiError> {
        let filename = parse_disposition(resp.header("content-disposition"), fallback_name);
        let mut buf = Vec::new();
        resp.into_reader().read_to_end(&mut buf).map_err(|e| ApiError::new(format!("Gagal membaca respons: {e}"), None))?;
        Ok((buf, filename))
    }

    fn to_api_error(err: ureq::Error) -> ApiError {
        match err {
            ureq::Error::Status(code, resp) => {
                let text = resp.into_string().unwrap_or_default();
                let msg = serde_json::from_str::<Value>(&text).map(|v| detail_message(&v)).ok().filter(|m| !m.is_empty()).unwrap_or_else(|| format!("Permintaan gagal (HTTP {code})."));
                ApiError::new(msg, Some(code))
            }
            ureq::Error::Transport(t) => ApiError::new(format!("Tidak dapat terhubung ke server: {t}"), None),
        }
    }

    pub fn request_raw(&self, method: &str, path: &str, body: Option<&Value>, form: Option<&[(&str, &str)]>, timeout_secs: u64) -> Result<(Vec<u8>, String), ApiError> {
        let url = self.url(path);
        let agent = Self::agent(timeout_secs);
        let mut req = agent.request(method, &url).set("Accept", "application/json").set("User-Agent", "ApotekPahala-Desktop-Rust/1.0");
        if !self.token.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", self.token));
        }
        let resp = if let Some(fields) = form {
            let pairs: Vec<(&str, &str)> = fields.to_vec();
            req.send_form(&pairs)
        } else if let Some(json_body) = body {
            req.set("Content-Type", "application/json").send_string(&json_body.to_string())
        } else if method == "GET" || method == "DELETE" {
            req.call()
        } else {
            req.send_string("")
        };
        match resp {
            Ok(r) => Self::handle_response(r, "download.bin").map(|(b, name)| (b, name)),
            Err(e) => Err(Self::to_api_error(e)),
        }
    }

    pub fn request(&self, method: &str, path: &str, body: Option<&Value>, timeout_secs: u64) -> Result<Value, ApiError> {
        let (bytes, _) = self.request_raw(method, path, body, None, timeout_secs)?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => Ok(v),
            Err(_) => Ok(Value::String(String::from_utf8_lossy(&bytes).to_string())),
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, ApiError> { self.request("GET", path, None, 120) }
    pub fn get_long(&self, path: &str) -> Result<Value, ApiError> { self.request("GET", path, None, 900) }
    pub fn post(&self, path: &str, body: &Value) -> Result<Value, ApiError> { self.request("POST", path, Some(body), 120) }
    pub fn post_empty(&self, path: &str) -> Result<Value, ApiError> { self.request("POST", path, None, 900) }
    pub fn put(&self, path: &str, body: &Value) -> Result<Value, ApiError> { self.request("PUT", path, Some(body), 120) }
    pub fn patch(&self, path: &str, body: &Value) -> Result<Value, ApiError> { self.request("PATCH", path, Some(body), 120) }
    pub fn delete(&self, path: &str) -> Result<Value, ApiError> { self.request("DELETE", path, None, 60) }
    pub fn post_json_long(&self, path: &str, body: &Value) -> Result<Value, ApiError> { self.request("POST", path, Some(body), 900) }

    pub fn login(&self, username: &str, password: &str) -> Result<Value, ApiError> {
        let (bytes, _) = self.request_raw("POST", "/auth/login", None, Some(&[("username", username), ("password", password)]), 30)?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::new(format!("Respons login tidak valid: {e}"), None))
    }

    pub fn download(&self, path: &str, fallback_name: &str) -> Result<(Vec<u8>, String), ApiError> {
        let agent = Self::agent(300);
        let url = self.url(path);
        let mut req = agent.get(&url).set("Accept", "*/*").set("User-Agent", "ApotekPahala-Desktop-Rust/1.0");
        if !self.token.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", self.token));
        }
        match req.call() {
            Ok(r) => Self::handle_response(r, fallback_name),
            Err(e) => Err(Self::to_api_error(e)),
        }
    }

    pub fn upload(&self, path: &str, file_field: &str, file_name: &str, file_bytes: &[u8], fields: &[(&str, String)], timeout_secs: u64) -> Result<Value, ApiError> {
        let boundary = format!("----ApotekPahala{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0));
        let mut body: Vec<u8> = Vec::new();
        for (name, value) in fields {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
        }
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend_from_slice(file_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let url = self.url(path);
        let agent = Self::agent(timeout_secs);
        let mut req = agent.post(&url).set("Content-Type", &format!("multipart/form-data; boundary={boundary}")).set("Accept", "application/json").set("User-Agent", "ApotekPahala-Desktop-Rust/1.0");
        if !self.token.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", self.token));
        }
        match req.send_bytes(&body) {
            Ok(r) => {
                let mut buf = Vec::new();
                r.into_reader().read_to_end(&mut buf).map_err(|e| ApiError::new(e.to_string(), None))?;
                Ok(serde_json::from_slice(&buf).unwrap_or(Value::Null))
            }
            Err(e) => Err(Self::to_api_error(e)),
        }
    }
}

// ------------------------- Preferences -------------------------

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub base_url: String,
    pub token: String,
    pub last_username: String,
    pub remember: bool,
    pub theme: String,
    pub font_scale: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            base_url: std::env::var("APOTEK_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.to_string()).trim_end_matches('/').to_string(),
            token: String::new(),
            last_username: String::new(),
            remember: true,
            theme: "light".into(),
            font_scale: "normal".into(),
        }
    }
}

pub fn prefs_path() -> PathBuf {
    if let Ok(p) = std::env::var("APOTEK_DESKTOP_PREFS") {
        return PathBuf::from(p);
    }
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("ApotekPahala").join("desktop-rust-prefs.json")
}

impl Prefs {
    pub fn load() -> Self {
        let path = prefs_path();
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(p) = serde_json::from_str::<Prefs>(&text) {
                return p;
            }
        }
        let p = Prefs::default();
        p.save();
        p
    }
    pub fn save(&self) {
        let path = prefs_path();
        if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(&path, text);
        }
    }
}
