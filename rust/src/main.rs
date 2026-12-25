mod api;
mod auth;
mod dashboard;
mod export;
mod imports;
mod ml;
mod pred;
mod procurement;
mod reports;
mod settings;
mod util;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use rusqlite::params;
use serde_json::{json, Value};
use std::sync::Arc;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use util::*;

async fn health(State(st): State<Shared>) -> Json<Value> {
    let (connected, medicines) = {
        let conn = st.db.lock().unwrap();
        let ok = conn.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)).is_ok();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM medicines", [], |r| r.get(0)).unwrap_or(0);
        (ok, count)
    };
    Json(json!({
        "status": if connected { "ok" } else { "degraded" },
        "app": APP_NAME,
        "version": APP_VERSION,
        "database": if connected { "connected" } else { "disconnected" },
        "medicines": medicines,
    }))
}

#[allow(dead_code)]
async fn root_health() -> Json<Value> {
    Json(json!({"status": "ok", "app": APP_NAME, "version": APP_VERSION}))
}

fn api_router() -> Router<Shared> {
    let r = Router::new()
        // Auth
        .route("/auth/login", post(auth::login))
        .route("/auth/me", get(auth::me))
        .route("/auth/change-password", post(auth::change_password))
        .route("/auth/logout", post(auth::logout))
        // Users
        .route("/users", get(auth::list_users).post(auth::create_user))
        .route("/users/:id", axum::routing::put(auth::update_user).delete(auth::deactivate_user))
        // Activities & notifications
        .route("/activities", get(auth::activities))
        .route("/notifications", get(auth::notifications))
        .route("/notifications/read-all", post(auth::mark_all))
        .route("/notifications/:id/read", post(auth::mark_read))
        // Dashboard
        .route("/dashboard/overview", get(dashboard::overview))
        // Medicines
        .route("/medicines", get(api::list_medicines).post(api::create_medicine))
        .route("/medicines/categories", get(api::medicine_categories))
        .route("/medicines/:id", get(api::get_medicine).put(api::update_medicine).delete(api::delete_medicine))
        // Sales
        .route("/sales", get(api::list_sales).post(api::create_sale))
        .route("/sales/summary", get(api::sales_summary))
        .route("/sales/export", get(api::export_sales))
        .route("/sales/:id", get(api::get_sale).put(api::update_sale).delete(api::delete_sale))
        // Weather
        .route("/weather", get(api::list_weather).post(api::create_weather))
        .route("/weather/bmkg/status", get(api::bmkg_status))
        .route("/weather/bmkg/banjar", post(api::bmkg_refresh))
        .route("/weather/summary", get(api::weather_summary))
        .route("/weather/export", get(api::export_weather))
        .route("/weather/:id", axum::routing::put(api::update_weather).delete(api::delete_weather))
        // Inventory
        .route("/inventory", get(api::list_inventory))
        .route("/inventory/summary", get(api::inventory_summary))
        .route("/inventory/movements", get(api::list_movements))
        .route("/inventory/export", get(api::export_inventory))
        .route("/inventory/:id/adjust", post(api::adjust_stock))
        .route("/inventory/:id/history", get(api::medicine_history))
        // Predictions
        .route("/predictions/options", get(pred::options))
        .route("/predictions/run", post(pred::run))
        .route("/predictions/latest", get(pred::latest))
        .route("/predictions/history", get(pred::history))
        .route("/predictions/comparison", get(pred::comparison))
        .route("/predictions/evaluations/summary", get(pred::evaluation_summary))
        .route("/predictions/feature-importance", get(pred::feature_importance))
        .route("/predictions/series", get(pred::series))
        .route("/predictions/model/status", get(pred::model_status))
        .route("/predictions/train-all", post(pred::train_all))
        .route("/predictions/:run_id/export", get(pred::export_prediction))
        // Procurement
        .route("/procurement", get(procurement::list_recommendations))
        .route("/procurement/latest", get(procurement::latest))
        .route("/procurement/generate", post(procurement::generate))
        .route("/procurement/simulate", post(procurement::simulate_handler))
        .route("/procurement/:id", get(procurement::get_recommendation))
        .route("/procurement/:id/approve", post(procurement::approve))
        .route("/procurement/:id/receive", post(procurement::receive))
        .route("/procurement/:id/cancel", post(procurement::cancel))
        .route("/procurement/:id/items/:item_id", patch(procurement::edit_item))
        .route("/procurement/:id/export", get(procurement::export_recommendation))
        // Reports
        .route("/reports/types", get(reports::types))
        .route("/reports/range", get(reports::range))
        .route("/reports/summary", get(reports::summary))
        .route("/reports/export", get(reports::export))
        // Settings
        .route("/settings", get(settings::get_settings))
        .route("/settings/model", axum::routing::put(settings::update_model))
        .route("/settings/procurement", axum::routing::put(settings::update_procurement))
        .route("/settings/display", axum::routing::put(settings::update_display))
        .route("/settings/profile", axum::routing::put(settings::update_profile))
        .route("/settings/app-info", get(|| async { Json(app_info()) }))
        .route("/settings/database/backups", get(settings::backups))
        .route("/settings/database/backup", post(settings::backup_database))
        .route("/settings/database/reset", post(settings::reset_database))
        .route("/settings/database/restore", post(settings::restore_database))
        // Imports
        .route("/imports/template/:kind", get(imports::template))
        .route("/imports/preview", post(imports::preview))
        .route("/imports/preview/:kind/:token", delete(imports::discard))
        .route("/imports/commit", post(imports::commit))
        .route("/imports/sync-operational", post(imports::sync_operational))
        .route("/imports/history", get(imports::history));
    r
}

fn ensure_initial_admin(conn: &rusqlite::Connection) {
    let user_count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap_or(0);
    if user_count > 0 {
        return;
    }
    let username = std::env::var("APOTEK_ADMIN_USERNAME").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "admin".into());
    let password = std::env::var("APOTEK_ADMIN_PASSWORD").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "admin123".into());
    let full_name = std::env::var("APOTEK_ADMIN_NAME").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "Administrator".into());
    // Ensure roles exist.
    let _ = conn.execute("INSERT OR IGNORE INTO roles (id, name, description) VALUES (1, 'admin', 'Administrator sistem')", []);
    let _ = conn.execute("INSERT OR IGNORE INTO roles (id, name, description) VALUES (2, 'petugas', 'Petugas apotek')", []);
    let role_id: i64 = conn.query_row("SELECT id FROM roles WHERE lower(name) = 'admin' LIMIT 1", [], |r| r.get(0)).unwrap_or(1);
    let now = db_now();
    let _ = conn.execute(
        "INSERT INTO users (username, full_name, email, password_hash, role_id, is_active, theme, font_scale, token_version, created_at, updated_at)
         VALUES (?1, ?2, NULL, ?3, ?4, 1, 'light', 'normal', 0, ?5, ?5)",
        params![username, full_name, hash_password(&password), role_id, now],
    );
}

#[tokio::main]
async fn main() {
    let state = config_from_env();
    ensure_schema(&state.db.lock().unwrap());
    ensure_initial_admin(&state.db.lock().unwrap());
    let shared: Shared = Arc::new(state);

    let cors = CorsLayer::new()
        .allow_origin([
            "http://localhost:5173".parse().unwrap(),
            "http://127.0.0.1:5173".parse().unwrap(),
            "http://localhost:8000".parse().unwrap(),
            "http://127.0.0.1:8000".parse().unwrap(),
        ])
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE, Method::OPTIONS])
        .allow_headers(Any);

    let dist = shared.root_dir.join("mobile-web").join("dist");
    let index = dist.join("index.html");
    let static_service = ServeDir::new(&dist).fallback(ServeFile::new(&index));

    let api = api_router()
        .route("/health", get(health))
        .route("/app-info", get(|| async { Json(app_info()) }))
        .with_state(shared.clone());

    let app = Router::new()
        .nest("/api", api)
        .route("/health", get(health))
        .fallback_service(static_service)
        .layer(cors)
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .with_state(shared.clone());

    let host = std::env::args().skip_while(|a| a != "--host").nth(1).unwrap_or_else(|| "127.0.0.1".to_string());
    let host = if host == "0.0.0.0" { "127.0.0.1".to_string() } else { host };
    let port = std::env::args().skip_while(|a| a != "--port").nth(1).and_then(|p| p.parse::<u16>().ok()).unwrap_or(8000);
    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind server address");
    println!("Apotek Pahala Rust server berjalan di http://{addr}");
    axum::serve(listener, app).await.expect("server error");
}

#[allow(dead_code)]
fn _unused_response(_: Response, _: StatusCode, _: HeaderMap) -> impl IntoResponse { "" }
