//! Launches the Rust backend server when it is not running yet (port of core/backend.py).
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::Duration;

pub fn find_root() -> PathBuf {
    if let Ok(dir) = std::env::var("APOTEK_ROOT_DIR") {
        let p = PathBuf::from(dir);
        if p.join("rust").exists() || p.join("mobile-web").exists() {
            return p;
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..6 {
            if let Some(dir) = cur {
                candidates.push(dir.clone());
                cur = dir.parent().map(|p| p.to_path_buf());
            } else {
                break;
            }
        }
    }
    for base in &candidates {
        if base.join("rust").join("target").exists() {
            return base.clone();
        }
    }
    if let Some(first) = candidates.into_iter().find(|p| p.join("mobile-web").exists()) {
        return first;
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn api_root(base_url: &str) -> String {
    base_url.trim_end_matches('/').trim_end_matches("/api").to_string()
}

pub fn health_ok(base_url: &str) -> bool {
    let root = api_root(base_url);
    let host_port = root.trim_start_matches("http://").trim_start_matches("https://");
    let addr = host_port.split('/').next().unwrap_or("127.0.0.1:8000").to_string();
    match TcpStream::connect_timeout(&addr.parse().unwrap_or_else(|_| "127.0.0.1:8000".parse().unwrap()), Duration::from_millis(800)) {
        Ok(_) => true,
        Err(_) => false,
    }
}

fn port_of(base_url: &str) -> u16 {
    let root = api_root(base_url);
    let host_port = root.trim_start_matches("http://").trim_start_matches("https://");
    let hp = host_port.split('/').next().unwrap_or("");
    hp.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()).unwrap_or(8000)
}

fn candidate_exes(root: &PathBuf) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("APOTEK_BACKEND_EXE") {
        out.push(PathBuf::from(p));
    }
    out.push(root.join("rust").join("target").join("release").join("apotek-pahala-server.exe"));
    out.push(root.join("rust").join("target").join("debug").join("apotek-pahala-server.exe"));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("apotek-pahala-server.exe"));
            out.push(dir.join("backend").join("apotek-pahala-server.exe"));
        }
    }
    out
}

/// Start the Rust backend when nothing listens on the configured port.
/// Returns the child process so it can be stopped when the desktop app closes.
pub fn ensure_backend(base_url: &str) -> Result<Option<Child>, String> {
    if health_ok(base_url) {
        return Ok(None);
    }
    let root = find_root();
    let exe = candidate_exes(&root).into_iter().find(|p| p.exists()).ok_or_else(|| {
        format!("Server belum berjalan dan berkas apotek-pahala-server.exe tidak ditemukan di {}. Jalankan server Rust terlebih dahulu.", root.join("rust").join("target").display())
    })?;
    let port = port_of(base_url);
    let storage = std::env::var("APOTEK_STORAGE_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("storage"));
    let _ = std::fs::create_dir_all(&storage);
    let db_path = std::env::var("APOTEK_DB_PATH").map(PathBuf::from).unwrap_or_else(|_| storage.join("apotek_pahala.db"));
    let backup_dir = std::env::var("APOTEK_BACKUP_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("backups"));
    let admin_user = std::env::var("APOTEK_ADMIN_USERNAME").unwrap_or_else(|_| "admin".to_string());
    let admin_pass = std::env::var("APOTEK_ADMIN_PASSWORD").unwrap_or_else(|_| "admin123".to_string());
    let admin_name = std::env::var("APOTEK_ADMIN_NAME").unwrap_or_else(|_| "Administrator".to_string());
    let mut cmd = Command::new(&exe);
    cmd.arg("--host").arg("127.0.0.1").arg("--port").arg(port.to_string());
    cmd.current_dir(&root);
    cmd.env("APOTEK_ROOT_DIR", &root)
        .env("APOTEK_STORAGE_DIR", &storage)
        .env("APOTEK_DB_PATH", &db_path)
        .env("APOTEK_BACKUP_DIR", &backup_dir)
        .env("APOTEK_ADMIN_USERNAME", &admin_user)
        .env("APOTEK_ADMIN_PASSWORD", &admin_pass)
        .env("APOTEK_ADMIN_NAME", &admin_name)
        .env("APOTEK_BMKG_AUTO", std::env::var("APOTEK_BMKG_AUTO").unwrap_or_else(|_| "0".to_string()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("Gagal menjalankan server backend: {e}"))?;
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(250));
        if health_ok(base_url) {
            return Ok(Some(child));
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("Server backend berhenti saat mulai (kode {:?}).", status.code()));
        }
    }
    let _ = child.kill();
    Err("Server backend tidak merespons setelah 20 detik.".to_string())
}
