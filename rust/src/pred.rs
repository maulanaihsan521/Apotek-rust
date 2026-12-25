//! Prediction endpoints and run persistence (port of ml/service.py + api/predictions.py).
use crate::api::csv_ok;
use crate::auth::sensitive;
use crate::dashboard::latest_runs_by_medicine;
use crate::export::*;
use crate::ml::*;
use crate::util::*;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::Json;
use chrono::{Duration, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

pub fn all_model_label(name: &str) -> &str {
    match name {
        "random_forest" => "Random Forest Regression",
        "decision_tree" => "Decision Tree Regression",
        "linear_regression" => "Linear Regression",
        "seasonal_naive" => "Baseline Seasonal-Naive (lag 52 pekan)",
        other => other,
    }
}

fn med_short(conn: &Connection, id: i64) -> Option<(i64, String, String, String, String)> {
    conn.query_row(
        "SELECT id, code, name, COALESCE(unit,'Strip'), COALESCE(category,'Umum') FROM medicines WHERE id = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .optional()
    .unwrap_or(None)
}

pub fn run_prediction(
    conn: &Connection,
    medicine_id: i64,
    horizon: i64,
    start_date: Option<NaiveDate>,
    user_id: Option<i64>,
    model_name: Option<&str>,
    save: bool,
    silent: bool,
) -> ApiResult<Value> {
    let med = med_short(conn, medicine_id).ok_or_else(|| not_found("Obat tidak ditemukan."))?;
    let config = get_model_config(conn);
    let requested = model_name.filter(|m| !m.is_empty()).unwrap_or_else(|| config.get("primary_model").and_then(|v| v.as_str()).unwrap_or("auto"));
    let last_observed: Option<String> = conn.query_row("SELECT MAX(sale_date) FROM sales", [], |r| r.get(0)).unwrap_or(None);
    let last_observed = last_observed.as_deref().and_then(parse_date);
    let weather_scenario = config.get("weather_scenario").and_then(|v| v.as_str()).unwrap_or("normal_iklim");
    let bundle = build_dataset(conn, medicine_id, last_observed, Some(weather_scenario)).map_err(|e| unprocessable(e.0))?;
    let mut start = match start_date {
        Some(d) => monday(d),
        None => {
            let base = last_observed.unwrap_or(bundle.last_week);
            monday(base + Duration::days(7))
        }
    };
    if start <= bundle.last_week {
        start = bundle.last_week + Duration::days(7);
    }
    let cfg = ModelConfig::from_value(&config);
    let horizon_usize = horizon.max(1) as usize;
    let result = train_and_evaluate(&bundle, &cfg, horizon_usize, Some(start), requested).map_err(unprocessable)?;
    let primary = result.primary.clone();
    let created_at = db_now();
    let mut run_params = config.as_object().cloned().unwrap_or_default();
    run_params.insert("requested_model".into(), json!(requested));
    run_params.insert("selected_model".into(), json!(primary));
    run_params.insert("selection_basis".into(), json!(result.selection_basis));
    run_params.insert("validation_size".into(), json!(result.validation_size));
    run_params.insert("baseline_name".into(), json!(result.baseline.get("name")));
    run_params.insert("baseline_test_wape".into(), result.baseline.get("test_metrics").and_then(|m| m.get("wape")).cloned().unwrap_or(Value::Null));
    run_params.insert("primary_beats_baseline_test".into(), result.baseline.get("primary_beats_baseline_test").cloned().unwrap_or(Value::Null));
    run_params.insert("recursive_backtest".into(), result.recursive_backtest.clone().unwrap_or(Value::Null));
    run_params.insert("interval_method".into(), json!(result.interval_method));
    run_params.insert("interval_nominal_coverage".into(), json!(0.95));
    let run_params_value = Value::Object(run_params);

    let tx_needed = save;
    if tx_needed { let _ = conn.execute_batch("BEGIN IMMEDIATE"); }
    let insert_run = (|| -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO prediction_runs (medicine_id, model_name, horizon_weeks, start_date, train_start, train_end, status,
             params_json, metrics_json, feature_importance_json, dataset_version, is_demo, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'completed', ?7, ?8, ?9, 'pos-daily-v2', 0, ?10, ?11)",
            params![
                med.0, primary, horizon, start.format("%Y-%m-%d").to_string(),
                result.train_start.format("%Y-%m-%d").to_string(), result.train_end.format("%Y-%m-%d").to_string(),
                run_params_value.to_string(), result.metrics.to_string(),
                Value::Array(result.feature_importance.clone()).to_string(), user_id, created_at
            ],
        )?;
        Ok(conn.last_insert_rowid())
    })();
    let run_id = match insert_run {
        Ok(id) => id,
        Err(e) => {
            if tx_needed { let _ = conn.execute_batch("ROLLBACK"); }
            return Err(ApiError::new(500, e.to_string()));
        }
    };
    let confirm = (|| -> rusqlite::Result<()> {
        for (i, ((d, a), p)) in result.backtest_dates.iter().zip(result.backtest_actual.iter()).zip(result.backtest_predicted.iter()).enumerate() {
            conn.execute(
                "INSERT INTO prediction_results (run_id, kind, week_number, target_date, predicted_value, actual_value) VALUES (?1,'backtest',?2,?3,?4,?5)",
                params![run_id, (i + 1) as i64, d.format("%Y-%m-%d").to_string(), py_round(*p, 2), py_round(*a, 2)],
            )?;
        }
        for i in 0..result.forecast_dates.len() {
            conn.execute(
                "INSERT INTO prediction_results (run_id, kind, week_number, target_date, predicted_value, lower_bound, upper_bound) VALUES (?1,'forecast',?2,?3,?4,?5,?6)",
                params![
                    run_id, (i + 1) as i64, result.forecast_dates[i].format("%Y-%m-%d").to_string(),
                    py_round(result.forecast_predicted[i], 2), py_round(result.forecast_lower[i], 2), py_round(result.forecast_upper[i], 2)
                ],
            )?;
        }
        if let Some(metrics_obj) = result.metrics.as_object() {
            for (name, values) in metrics_obj {
                let exists: Option<i64> = conn
                    .query_row("SELECT id FROM model_evaluations WHERE medicine_id = ?1 AND model_name = ?2", params![med.0, name], |r| r.get(0))
                    .optional()?;
                let mae = values.get("mae").and_then(|v| v.as_f64());
                let rmse = values.get("rmse").and_then(|v| v.as_f64());
                let mape = values.get("mape").and_then(|v| v.as_f64());
                let wape = values.get("wape").and_then(|v| v.as_f64());
                let zero = values.get("mape_zero_actual").and_then(|v| v.as_i64()).unwrap_or(0);
                if let Some(id) = exists {
                    conn.execute(
                        "UPDATE model_evaluations SET mae=?1, rmse=?2, mape=?3, wape=?4, train_size=?5, test_size=?6, mape_zero_actual=?7,
                         params_json=?8, feature_importance_json=?9, dataset_version='pos-daily-v2', is_demo=0, trained_at=?10 WHERE id=?11",
                        params![mae, rmse, mape, wape, result.train_size as i64, result.test_size as i64, zero,
                            run_params_value.to_string(), Value::Array(result.feature_importance.clone()).to_string(), created_at, id],
                    )?;
                } else {
                    conn.execute(
                        "INSERT INTO model_evaluations (medicine_id, model_name, mae, rmse, mape, wape, train_size, test_size, mape_zero_actual,
                         params_json, feature_importance_json, trained_at, dataset_version, is_demo)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'pos-daily-v2',0)",
                        params![med.0, name, mae, rmse, mape, wape, result.train_size as i64, result.test_size as i64, zero,
                            run_params_value.to_string(), Value::Array(result.feature_importance.clone()).to_string(), created_at],
                    )?;
                }
            }
        }
        Ok(())
    })();
    if let Err(e) = confirm {
        if tx_needed { let _ = conn.execute_batch("ROLLBACK"); }
        return Err(ApiError::new(500, e.to_string()));
    }
    if !silent {
        log_activity(conn, user_id, "prediction", &format!("Prediksi {} {} pekan berhasil dijalankan.", med.2, horizon), Some("prediction_run"), Some(run_id));
        notify(conn, "prediction", "Prediksi selesai", &format!("Prakiraan {} untuk {} pekan telah diperbarui.", med.2, horizon), "success", None);
    }
    if tx_needed { let _ = conn.execute_batch("COMMIT"); }

    let backtest: Vec<Value> = result.backtest_dates.iter().zip(result.backtest_actual.iter()).zip(result.backtest_predicted.iter())
        .map(|((d, a), p)| json!({"week": d.format("%Y-%m-%d").to_string(), "actual": a, "predicted": p})).collect();
    let forecast: Vec<Value> = (0..result.forecast_dates.len())
        .map(|i| json!({
            "week_number": i + 1,
            "date": result.forecast_dates[i].format("%Y-%m-%d").to_string(),
            "predicted": py_round(result.forecast_predicted[i], 2),
            "lower_bound": py_round(result.forecast_lower[i], 2),
            "upper_bound": py_round(result.forecast_upper[i], 2),
        })).collect();
    Ok(json!({
        "run_id": run_id,
        "medicine": {"id": med.0, "code": med.1, "name": med.2, "unit": med.3, "category": med.4},
        "model_name": primary,
        "model_label": model_label(&primary),
        "horizon_weeks": horizon,
        "start_date": start.format("%Y-%m-%d").to_string(),
        "train_start": result.train_start.format("%Y-%m-%d").to_string(),
        "train_end": result.train_end.format("%Y-%m-%d").to_string(),
        "created_at": iso_from_db(&created_at),
        "is_demo": false,
        "metrics": result.metrics,
        "feature_importance": result.feature_importance,
        "train_size": result.train_size,
        "validation_size": result.validation_size,
        "test_size": result.test_size,
        "selection_basis": result.selection_basis,
        "validation_metrics": result.validation_metrics,
        "baseline": result.baseline,
        "recursive_backtest": result.recursive_backtest,
        "interval_method": result.interval_method,
        "interval_nominal_coverage": 0.95,
        "backtest": backtest,
        "forecast": forecast,
        "params": run_params_value,
    }))
}

pub fn serialize_run(conn: &Connection, run_id: i64) -> Option<Value> {
    let row = conn.query_row(
        "SELECT id, medicine_id, COALESCE(model_name,'random_forest'), COALESCE(horizon_weeks,4), start_date, train_start, train_end,
                params_json, metrics_json, feature_importance_json, is_demo, created_at, created_by FROM prediction_runs WHERE id = ?1",
        params![run_id],
        |r| Ok((
            r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?,
            r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, Option<String>>(6)?,
            r.get::<_, Option<String>>(7)?, r.get::<_, Option<String>>(8)?, r.get::<_, Option<String>>(9)?,
            r.get::<_, Option<bool>>(10)?.unwrap_or(false), r.get::<_, Option<String>>(11)?, r.get::<_, Option<i64>>(12)?,
        )),
    ).optional().ok().flatten()?;
    let (id, med_id, model_name, horizon, start_date, train_start, train_end, params_raw, metrics_raw, fi_raw, is_demo, created_at, _created_by) = row;
    let med = med_short(conn, med_id)?;
    let metrics: Value = metrics_raw.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| json!({}));
    let fi: Value = fi_raw.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| json!([]));
    let params: Value = params_raw.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| json!({}));
    let mut backtest = Vec::new();
    let mut actuals = Vec::new();
    let mut forecast = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT kind, week_number, target_date, predicted_value, actual_value, lower_bound, upper_bound FROM prediction_results WHERE run_id = ?1 ORDER BY kind DESC, week_number") {
        if let Ok(rows) = stmt.query_map(params![id], |r| Ok((
            r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?,
            r.get::<_, Option<f64>>(4)?, r.get::<_, Option<f64>>(5)?, r.get::<_, Option<f64>>(6)?,
        ))) {
            for (kind, week, target, pred, actual, lower, upper) in rows.flatten() {
                if kind == "forecast" {
                    forecast.push(json!({"week_number": week, "date": target, "predicted": pred, "lower_bound": lower, "upper_bound": upper}));
                } else {
                    actuals.push(json!({"week": target, "value": actual}));
                    backtest.push(json!({"week": target, "actual": actual.unwrap_or(0.0), "predicted": pred}));
                }
            }
        }
    }
    forecast.sort_by_key(|f| f["week_number"].as_i64().unwrap_or(0));
    let eval: Option<(Option<i64>, Option<i64>)> = conn
        .query_row("SELECT test_size, train_size FROM model_evaluations WHERE medicine_id = ?1 AND model_name = ?2", params![med_id, model_name], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional().ok().flatten();
    let validation_size = params.get("validation_size").cloned().unwrap_or(Value::Null);
    Some(json!({
        "run_id": id,
        "medicine": {"id": med.0, "code": med.1, "name": med.2, "unit": med.3, "category": med.4},
        "model_name": model_name,
        "model_label": model_label(&model_name),
        "horizon_weeks": horizon,
        "start_date": start_date,
        "train_start": train_start,
        "train_end": train_end,
        "created_at": created_at.as_deref().map(iso_from_db),
        "is_demo": is_demo,
        "metrics": metrics,
        "feature_importance": fi,
        "train_size": eval.and_then(|e| e.1).or_else(|| params.get("train_size").and_then(|v| v.as_i64())),
        "validation_size": validation_size,
        "test_size": eval.and_then(|e| e.0).or_else(|| params.get("test_size").and_then(|v| v.as_i64())),
        "selection_basis": params.get("selection_basis").cloned().unwrap_or(Value::Null),
        "validation_metrics": params.get("validation_metrics").cloned().unwrap_or(Value::Null),
        "baseline": params.get("baseline").cloned().unwrap_or(Value::Null),
        "recursive_backtest": params.get("recursive_backtest").cloned().unwrap_or(Value::Null),
        "interval_method": params.get("interval_method").cloned().unwrap_or(Value::Null),
        "interval_nominal_coverage": params.get("interval_nominal_coverage").cloned().unwrap_or(Value::Null),
        "backtest": backtest,
        "forecast": forecast,
        "params": params,
        "actuals": actuals,
    }))
}

pub fn latest_run_id(conn: &Connection, medicine_id: i64, min_horizon: i64) -> Option<i64> {
    conn.query_row(
        "SELECT id FROM prediction_runs WHERE medicine_id = ?1 AND status = 'completed' AND horizon_weeks >= ?2 ORDER BY created_at DESC, id DESC LIMIT 1",
        params![medicine_id, min_horizon],
        |r| r.get(0),
    ).optional().ok().flatten()
}

pub fn forecast_for(conn: &Connection, medicine_id: i64, weeks: i64) -> (f64, Option<i64>) {
    let weeks = weeks.max(1);
    let mut run = latest_run_id(conn, medicine_id, weeks);
    if run.is_none() {
        if med_short(conn, medicine_id).is_none() { return (0.0, None); }
        if run_prediction(conn, medicine_id, weeks, None, None, None, true, true).is_ok() {
            run = latest_run_id(conn, medicine_id, weeks);
        }
    }
    if let Some(rid) = run {
        if let Ok(mut stmt) = conn.prepare("SELECT predicted_value FROM prediction_results WHERE run_id = ?1 AND kind = 'forecast'") {
            let sum: f64 = stmt.query_map(params![rid], |r| r.get::<_, f64>(0)).map(|it| it.flatten().sum()).unwrap_or(0.0);
            return (sum, Some(rid));
        }
    }
    (0.0, None)
}

// ------------------------- Handlers -------------------------

pub async fn options(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let mut stmt = conn.prepare(
        "SELECT m.id, m.name, m.code, COALESCE(m.unit,'Strip'), COALESCE(m.is_priority,0), COUNT(DISTINCT s.sale_date)
         FROM medicines m LEFT JOIN sales s ON s.medicine_id = m.id WHERE COALESCE(m.is_active,1) = 1
         GROUP BY m.id ORDER BY COALESCE(m.is_priority,0) DESC, m.name",
    ).map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows: Vec<(i64, String, String, String, bool, i64)> = stmt.query_map([], |r| Ok((
        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, Option<bool>>(4)?.unwrap_or(false), r.get(5)?,
    ))).map_err(|e| ApiError::new(500, e.to_string()))?.flatten().collect();
    let mut latest: HashMap<i64, Value> = HashMap::new();
    if let Ok(mut s2) = conn.prepare("SELECT medicine_id, created_at FROM prediction_runs ORDER BY created_at DESC, id DESC") {
        if let Ok(rs) = s2.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))) {
            for (mid, created) in rs.flatten() {
                latest.entry(mid).or_insert(json!(created.map(|c| iso_from_db(&c))));
            }
        }
    }
    let out: Vec<Value> = rows.into_iter().map(|(id, name, code, unit, prio, days)| json!({
        "id": id, "name": name, "code": code, "unit": unit, "is_priority": prio, "sales_days": days,
        "last_prediction": latest.get(&id).cloned().unwrap_or(Value::Null),
    })).collect();
    Ok(Json(json!(out)))
}

pub async fn run(State(st): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    let med_id = body.get("medicine_id").and_then(|v| v.as_i64()).ok_or_else(|| unprocessable("medicine_id wajib diisi."))?;
    let horizon = as_i64(&body, "horizon_weeks", 4);
    if ![1, 2, 4, 8, 12].contains(&horizon) {
        return Err(unprocessable("horizon_weeks harus salah satu dari 1, 2, 4, 8, 12."));
    }
    let model_name = body.get("model_name").and_then(|v| v.as_str()).unwrap_or("auto").to_string();
    if !["auto", "random_forest", "decision_tree", "linear_regression"].contains(&model_name.as_str()) {
        return Err(unprocessable("model_name tidak valid."));
    }
    let start_raw = body.get("start_date").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let start = match start_raw {
        Some(s) => Some(parse_date(s).ok_or_else(|| unprocessable("start_date tidak valid."))?),
        None => None,
    };
    let save = body.get("save").and_then(|v| v.as_bool()).unwrap_or(true);
    sensitive(user.id, "prediction_run")?;
    if med_short(&conn, med_id).is_none() {
        return Err(not_found("Obat tidak ditemukan."));
    }
    let payload = run_prediction(&conn, med_id, horizon, start, Some(user.id), Some(&model_name), save, false)?;
    Ok(Json(payload))
}

pub async fn latest(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    if let Some(mid) = q.get("medicine_id").and_then(|v| v.parse::<i64>().ok()) {
        return Ok(Json(match latest_run_id(&conn, mid, 1).and_then(|rid| serialize_run(&conn, rid)) {
            Some(mut v) => { v["available"] = json!(true); v }
            None => json!({"available": false, "message": "Belum ada prediksi untuk obat ini."}),
        }));
    }
    let ids: Vec<i64> = conn.prepare("SELECT id FROM medicines WHERE COALESCE(is_active,1) = 1").ok()
        .and_then(|mut s| s.query_map([], |r| r.get::<_, i64>(0)).ok().map(|it| it.flatten().collect())).unwrap_or_default();
    let mut runs = Map::new();
    for id in ids {
        if let Some(rid) = latest_run_id(&conn, id, 1) {
            if let Some(v) = serialize_run(&conn, rid) {
                runs.insert(id.to_string(), v);
            }
        }
    }
    Ok(Json(json!({"available": !runs.is_empty(), "runs": runs})))
}

pub async fn history(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let limit = q.get("limit").and_then(|v| v.parse::<i64>().ok()).unwrap_or(20);
    if !(1..=100).contains(&limit) { return Err(unprocessable("limit harus antara 1 dan 100.")); }
    let med_filter = q.get("medicine_id").and_then(|v| v.parse::<i64>().ok());
    let sql = format!(
        "SELECT r.id, r.medicine_id, m.name, COALESCE(r.model_name,'random_forest'), COALESCE(r.horizon_weeks,4), r.start_date, COALESCE(r.status,'completed'),
                r.created_at, r.metrics_json, COALESCE(r.is_demo,0) FROM prediction_runs r JOIN medicines m ON m.id = r.medicine_id {}
         ORDER BY r.created_at DESC LIMIT ?1",
        if med_filter.is_some() { "WHERE r.medicine_id = ?2" } else { "" }
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let mapper = |r: &rusqlite::Row| -> rusqlite::Result<(i64, i64, String, String, i64, String, String, Option<String>, Option<String>, bool)> {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?))
    };
    let rows: Vec<_> = if let Some(mid) = med_filter {
        stmt.query_map(params![limit, mid], mapper)
    } else {
        stmt.query_map(params![limit], mapper)
    }.map_err(|e| ApiError::new(500, e.to_string()))?.flatten().collect();
    let out: Vec<Value> = rows.into_iter().map(|(id, med_id, name, model, horizon, start, status, created, metrics, is_demo)| json!({
        "id": id, "medicine_id": med_id, "medicine_name": name, "model_name": model, "model_label": model_label(&model),
        "horizon_weeks": horizon, "start_date": start, "status": status,
        "created_at": created.as_deref().map(iso_from_db),
        "metrics": metrics.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_else(|| json!({})),
        "is_demo": is_demo,
    })).collect();
    Ok(Json(json!(out)))
}

pub async fn comparison(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let med_filter = q.get("medicine_id").and_then(|v| v.parse::<i64>().ok());
    let sql = format!(
        "SELECT e.medicine_id, m.name, e.model_name, e.mae, e.rmse, e.mape, e.wape, e.train_size, e.test_size, e.mape_zero_actual, e.trained_at, COALESCE(e.is_demo,0)
         FROM model_evaluations e JOIN medicines m ON m.id = e.medicine_id {}",
        if med_filter.is_some() { "WHERE e.medicine_id = ?1" } else { "" }
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| ApiError::new(500, e.to_string()))?;
    let mapper = |r: &rusqlite::Row| -> rusqlite::Result<(i64, String, String, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<i64>, Option<i64>, Option<i64>, Option<String>, bool)> {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?))
    };
    let rows: Vec<_> = if let Some(mid) = med_filter {
        stmt.query_map(params![mid], mapper)
    } else {
        stmt.query_map([], mapper)
    }.map_err(|e| ApiError::new(500, e.to_string()))?.flatten().collect();
    let out: Vec<Value> = rows.into_iter().map(|(mid, name, model, mae, rmse, mape, wape, train, test, zero, trained, is_demo)| json!({
        "medicine_id": mid, "medicine_name": name, "model_name": model, "model_label": all_model_label(&model),
        "mae": mae, "rmse": rmse, "mape": mape, "wape": wape,
        "accuracy_indikatif": wape.map(|w| py_round((100.0 - w).max(0.0), 2)),
        "train_size": train, "test_size": test, "mape_zero_actual": zero,
        "trained_at": trained.as_deref().map(iso_from_db), "is_demo": is_demo,
    })).collect();
    Ok(Json(json!(out)))
}

pub async fn evaluation_summary(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let mut stmt = conn.prepare(
        "SELECT model_name, AVG(mae), AVG(rmse), AVG(mape), AVG(wape), COUNT(id), MAX(trained_at) FROM model_evaluations GROUP BY model_name",
    ).map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows: Vec<(String, Option<f64>, Option<f64>, Option<f64>, Option<f64>, i64, Option<String>)> = stmt.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
    }).map_err(|e| ApiError::new(500, e.to_string()))?.flatten().collect();
    let mut result: Vec<Value> = rows.into_iter().map(|(name, mae, rmse, mape, wape, count, trained)| json!({
        "model_name": name, "model_label": all_model_label(&name),
        "mae": mae.map(|v| py_round(v, 2)), "rmse": rmse.map(|v| py_round(v, 2)),
        "mape": mape.map(|v| py_round(v, 2)), "wape": wape.map(|v| py_round(v, 2)),
        "accuracy_indikatif": wape.map(|w| py_round((100.0 - w).max(0.0), 2)),
        "medicine_count": count, "trained_at": trained.as_deref().map(iso_from_db),
    })).collect();
    let order = |n: &str| match n { "random_forest" => 0, "linear_regression" => 1, "decision_tree" => 2, "seasonal_naive" => 3, _ => 9 };
    result.sort_by_key(|v| order(v["model_name"].as_str().unwrap_or("")));
    Ok(Json(json!(result)))
}

pub async fn feature_importance(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let mid: i64 = q.get("medicine_id").and_then(|v| v.parse().ok()).ok_or_else(|| unprocessable("medicine_id wajib diisi."))?;
    let run: Option<(String, Option<String>, Option<String>)> = latest_run_id(&conn, mid, 1).and_then(|rid| {
        conn.query_row("SELECT COALESCE(model_name,'random_forest'), feature_importance_json, created_at FROM prediction_runs WHERE id = ?1", params![rid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        }).optional().ok().flatten()
    });
    match run {
        None => Ok(Json(json!({"available": false, "features": []}))),
        Some((model, fi_raw, created)) => {
            let mut features: Vec<Value> = fi_raw.as_deref().and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok()).unwrap_or_default();
            features.truncate(12);
            Ok(Json(json!({
                "available": !features.is_empty(), "medicine_id": mid, "model_name": model,
                "features": features, "trained_at": created.as_deref().map(iso_from_db),
            })))
        }
    }
}

pub async fn series(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let mid: i64 = q.get("medicine_id").and_then(|v| v.parse().ok()).ok_or_else(|| unprocessable("medicine_id wajib diisi."))?;
    let weeks = q.get("weeks").and_then(|v| v.parse::<i64>().ok()).unwrap_or(52);
    if !(8..=104).contains(&weeks) { return Err(unprocessable("weeks harus antara 8 dan 104.")); }
    let bundle = match build_dataset(&conn, mid, None, None) {
        Ok(b) => b,
        Err(e) => return Ok(Json(json!({"available": false, "message": e.0, "history": []}))),
    };
    let n = bundle.weekly.weeks.len();
    let start = n.saturating_sub(weeks as usize);
    let hist: Vec<Value> = (start..n).map(|i| json!({"week": bundle.weekly.weeks[i].format("%Y-%m-%d").to_string(), "demand": bundle.weekly.demand[i] as i64})).collect();
    let slice = &bundle.weekly.demand[start..];
    let avg = slice.iter().sum::<f64>() / slice.len().max(1) as f64;
    let max = slice.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    Ok(Json(json!({
        "available": true, "history": hist, "average": py_round(avg, 1), "maximum": max as i64,
        "active_weeks": slice.iter().filter(|v| **v > 0.0).count(), "total_weeks": slice.len(),
    })))
}

pub const METRICS_NOTE: &str = "MAE dan RMSE dalam satuan unit. WAPE adalah ukuran kesalahan utama (total selisih dibagi total permintaan aktual) dan lebih stabil daripada MAPE saat permintaan mingguan sangat rendah. MAPE dihitung hanya pada pekan dengan nilai aktual lebih dari nol. Sejak iterasi 1, mode otomatis memilih algoritma berdasarkan WAPE data validasi, sedangkan metrik yang dilaporkan dihitung pada data uji terpisah yang tidak dipakai untuk pemilihan, dengan baseline seasonal-naive (lag 52 pekan) sebagai pembanding. Akurasi indikatif adalah 100 dikurangi WAPE, bukan akurasi statistik. Sejak iterasi 2 payload prediksi juga menyertakan backtest rekursif rolling-origin multi-pekan (recursive_backtest) yang meniru prakiraan produksi, dan interval prakiraan dikalibrasi conformal per langkah horizon dengan cakupan empiris pada origin yang ditahan. Data aktual berasal dari transaksi penjualan harian kasir Apotek Pahala.";

pub async fn model_status(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let config = get_model_config(&conn);
    let ev_count: i64 = conn.query_row("SELECT COUNT(*) FROM model_evaluations", [], |r| r.get(0)).unwrap_or(0);
    let last_trained: Option<String> = conn.query_row("SELECT MAX(trained_at) FROM model_evaluations", [], |r| r.get(0)).unwrap_or(None);
    let trained_medicines: i64 = conn.query_row("SELECT COUNT(DISTINCT medicine_id) FROM model_evaluations", [], |r| r.get(0)).unwrap_or(0);
    let sales_count: i64 = conn.query_row("SELECT COUNT(*) FROM sales", [], |r| r.get(0)).unwrap_or(0);
    let (min_date, max_date): (Option<String>, Option<String>) = conn.query_row("SELECT MIN(sale_date), MAX(sale_date) FROM sales", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((None, None));
    let unique_meds: i64 = conn.query_row("SELECT COUNT(DISTINCT medicine_id) FROM sales", [], |r| r.get(0)).unwrap_or(0);
    let primary = config.get("primary_model").and_then(|v| v.as_str()).unwrap_or("auto").to_string();
    let label = if primary == "auto" { "Otomatis (WAPE validasi terkecil)".to_string() } else { model_label(&primary).to_string() };
    Ok(Json(json!({
        "ready": ev_count > 0,
        "model_config": config,
        "primary_model": primary,
        "primary_model_label": label,
        "trained_medicines": trained_medicines,
        "last_trained_at": last_trained.as_deref().map(iso_from_db),
        "dataset": {
            "sales_records": sales_count, "date_start": min_date, "date_end": max_date,
            "medicines_with_sales": unique_meds, "label": DATA_LABEL,
        },
        "metrics_note": METRICS_NOTE,
    })))
}

pub async fn train_all(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    sensitive(admin.id, "train_all")?;
    let started = std::time::Instant::now();
    let meds: Vec<(i64, String)> = conn.prepare("SELECT id, name FROM medicines WHERE COALESCE(is_active,1) = 1").ok()
        .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).ok().map(|it| it.flatten().collect()))
        .unwrap_or_default();
    let mut trained: Vec<String> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for (id, name) in meds {
        let horizon = get_model_config(&conn).get("horizon_weeks").and_then(|v| v.as_i64()).unwrap_or(4).clamp(1, 52);
        match run_prediction(&conn, id, horizon, None, Some(admin.id), None, true, true) {
            Ok(_) => trained.push(name),
            Err(e) => failed.push(json!({"medicine": name, "error": e.detail})),
        }
    }
    log_activity(&conn, Some(admin.id), "training", &format!("Pelatihan ulang model selesai untuk {} obat.", trained.len()), Some("model"), None);
    notify(&conn, "training", "Training model selesai", &format!("{} obat berhasil dilatih ulang.", trained.len()), "success", None);
    Ok(Json(json!({
        "trained": trained.len(),
        "failed": failed,
        "duration_seconds": py_round(started.elapsed().as_secs_f64(), 1),
        "message": format!("{} model berhasil dilatih ulang.", trained.len()),
    })))
}

fn fmt_thousands_num(v: f64) -> String {
    let s = format!("{:.0}", v);
    let neg = s.starts_with('-');
    let digits = s.trim_start_matches('-');
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    if neg { format!("-{out}") } else { out }
}

pub async fn export_prediction(State(st): State<Shared>, headers: HeaderMap, Path(run_id): Path<i64>, Query(q): Query<HashMap<String, String>>) -> ApiResult<Response> {
    let conn = st.db.lock().unwrap();
    auth_user(&st, &conn, &headers)?;
    let fmt = q.get("fmt").cloned().unwrap_or_else(|| "csv".into());
    let payload = serialize_run(&conn, run_id).ok_or_else(|| not_found("Riwayat prediksi tidak ditemukan."))?;
    let med_code = payload["medicine"]["code"].as_str().unwrap_or("obat").to_string();
    let med_name = payload["medicine"]["name"].as_str().unwrap_or("").to_string();
    let med_unit = payload["medicine"]["unit"].as_str().unwrap_or("").to_string();
    let start_date = payload["start_date"].as_str().unwrap_or("").to_string();
    let forecasts = payload["forecast"].as_array().cloned().unwrap_or_default();
    let columns = vec!["Pekan".to_string(), "Tanggal".to_string(), "Prediksi (unit)".to_string(), "Batas Bawah".to_string(), "Batas Atas".to_string()];
    let rows: Vec<Vec<Value>> = forecasts.iter().map(|f| vec![f["week_number"].clone(), f["date"].clone(), f["predicted"].clone(), f["lower_bound"].clone(), f["upper_bound"].clone()]).collect();
    let filename = format!("Prediksi_{}", med_code);
    let last_date = forecasts.last().and_then(|f| f["date"].as_str()).unwrap_or(&start_date).to_string();
    let meta = vec![
        ("Periode".to_string(), format!("{} s.d. {}", start_date, last_date)),
        ("Obat".to_string(), med_name.clone()),
        ("Model".to_string(), payload["model_label"].as_str().unwrap_or("").to_string()),
    ];
    if fmt == "xlsx" {
        return Ok(xlsx_response(&format!("Prediksi Permintaan - {med_name}"), &meta, &columns, &rows, &filename));
    }
    if fmt == "pdf" {
        let model_name = payload["model_name"].as_str().unwrap_or("");
        let metrics = &payload["metrics"][model_name];
        let get = |k: &str| metrics.get(k).map(|v| v.to_string()).unwrap_or_else(|| "-".into());
        let total: f64 = forecasts.iter().map(|f| f["predicted"].as_f64().unwrap_or(0.0)).sum();
        let summary = vec![
            ("Obat".to_string(), med_name.clone()),
            ("Model".to_string(), payload["model_label"].as_str().unwrap_or("").to_string()),
            ("Horizon".to_string(), format!("{} pekan", payload["horizon_weeks"])),
            ("MAE".to_string(), format!("{} unit", get("mae"))),
            ("RMSE".to_string(), format!("{} unit", get("rmse"))),
            ("WAPE".to_string(), format!("{}%", get("wape"))),
            ("MAPE".to_string(), format!("{}%", get("mape"))),
            ("Total prakiraan".to_string(), format!("{} {}", fmt_thousands_num(total), med_unit)),
        ];
        let table: Vec<Vec<Value>> = forecasts.iter().map(|f| vec![
            Value::from(f["week_number"].as_i64().unwrap_or(0)), Value::String(f["date"].as_str().unwrap_or("").to_string()),
            Value::String(fmt_thousands_num(f["predicted"].as_f64().unwrap_or(0.0))),
            Value::String(fmt_thousands_num(f["lower_bound"].as_f64().unwrap_or(0.0))),
            Value::String(fmt_thousands_num(f["upper_bound"].as_f64().unwrap_or(0.0))),
        ]).collect();
        let notes = "Prakiraan merupakan estimasi model dan bukan kepastian. Cuaca horizon menggunakan skenario normal iklim.";
        return Ok(pdf_response(&format!("Prediksi Permintaan - {med_name}"), &meta, &summary,
            &["Pekan".to_string(), "Tanggal".to_string(), "Prediksi".to_string(), "Batas Bawah".to_string(), "Batas Atas".to_string()], &table, &filename, Some(notes)));
    }
    Ok(csv_response(&columns, &rows, &filename))
}

pub fn parse_iso_list(v: &Value) -> HashSet<i64> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default()
}

pub fn _unused(_: &BTreeMap<i64, i64>) {}
