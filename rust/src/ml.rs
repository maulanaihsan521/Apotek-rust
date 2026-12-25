//! Machine-learning core ported from Python: weekly features, linear regression,
//! decision tree, random forest, evaluation, recursive backtest and conformal intervals.
use crate::util::*;
use chrono::{Datelike, Duration, NaiveDate};
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::HashMap;

pub const LAGS: [usize; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 52];
pub const ROLL_WINDOWS: [usize; 3] = [4, 8, 12];
pub const FEATURE_COLUMNS: [&str; 20] = [
    "lag_1", "lag_2", "lag_3", "lag_4", "lag_5", "lag_6", "lag_7", "lag_8", "lag_52",
    "roll_mean_4", "roll_mean_8", "roll_mean_12", "roll_std_4", "week_of_year", "sin_week",
    "cos_week", "month", "temperature", "rainfall", "humidity",
];
pub const MODEL_NAMES: [&str; 3] = ["random_forest", "decision_tree", "linear_regression"];
pub const BASELINE_NAME: &str = "seasonal_naive";

pub fn model_label(name: &str) -> &str {
    match name {
        "random_forest" => "Random Forest Regression",
        "decision_tree" => "Decision Tree Regression",
        "linear_regression" => "Linear Regression",
        "seasonal_naive" => "Baseline Seasonal-Naive (lag 52 pekan)",
        other => other,
    }
}

pub fn feature_label(name: &str) -> &str {
    match name {
        "lag_1" => "Permintaan 1 pekan lalu",
        "lag_2" => "Permintaan 2 pekan lalu",
        "lag_3" => "Permintaan 3 pekan lalu",
        "lag_4" => "Permintaan 4 pekan lalu",
        "lag_5" => "Permintaan 5 pekan lalu",
        "lag_6" => "Permintaan 6 pekan lalu",
        "lag_7" => "Permintaan 7 pekan lalu",
        "lag_8" => "Permintaan 8 pekan lalu",
        "lag_52" => "Permintaan pekan sama tahun lalu",
        "roll_mean_4" => "Rata-rata 4 pekan terakhir",
        "roll_mean_8" => "Rata-rata 8 pekan terakhir",
        "roll_mean_12" => "Rata-rata 12 pekan terakhir",
        "roll_std_4" => "Fluktuasi 4 pekan terakhir",
        "week_of_year" => "Pekan ke berapa dalam tahun",
        "sin_week" => "Pola musiman (sinus)",
        "cos_week" => "Pola musiman (cosinus)",
        "month" => "Bulan",
        "temperature" => "Suhu rata-rata",
        "rainfall" => "Curah hujan",
        "humidity" => "Kelembapan",
        other => other,
    }
}

#[derive(Debug)]
pub struct InsufficientData(pub String);

pub struct Weekly {
    pub weeks: Vec<NaiveDate>,
    pub demand: Vec<f64>,
}

#[derive(Clone)]
pub struct WeatherWeek {
    pub week: NaiveDate,
    pub iso_week: u32,
    pub temperature: f64,
    pub rainfall: f64,
    pub humidity: f64,
}

pub struct Bundle {
    pub features: Vec<Vec<f64>>,
    pub y: Vec<f64>,
    pub dates: Vec<NaiveDate>,
    pub weekly: Weekly,
    pub last_week: NaiveDate,
    pub weather_weekly: Vec<WeatherWeek>,
    pub weather_scenario: String,
    pub forecast_weather_weekly: Vec<WeatherWeek>,
}

fn iso_week(d: NaiveDate) -> u32 {
    d.iso_week().week()
}

pub fn load_weekly(conn: &Connection, medicine_id: i64, through: Option<NaiveDate>) -> Result<Weekly, InsufficientData> {
    let mut stmt = conn
        .prepare("SELECT sale_date, quantity FROM sales WHERE medicine_id = ?1")
        .map_err(|e| InsufficientData(e.to_string()))?;
    let rows: Vec<(String, f64)> = stmt
        .query_map(params![medicine_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1)?.unwrap_or(0.0))))
        .map_err(|e| InsufficientData(e.to_string()))?
        .flatten()
        .collect();
    if rows.is_empty() {
        return Err(InsufficientData(
            "Belum ada data permintaan untuk obat ini. Tambahkan data terlebih dahulu.".into(),
        ));
    }
    let mut per_week: HashMap<NaiveDate, f64> = HashMap::new();
    for (day, qty) in rows {
        if let Some(d) = parse_date(&day) {
            *per_week.entry(monday(d)).or_insert(0.0) += qty;
        }
    }
    let min_week = *per_week.keys().min().unwrap();
    let mut end_week = *per_week.keys().max().unwrap();
    if let Some(t) = through {
        end_week = end_week.max(monday(t));
    }
    let mut weeks = Vec::new();
    let mut demand = Vec::new();
    let mut w = min_week;
    while w <= end_week {
        weeks.push(w);
        demand.push(*per_week.get(&w).unwrap_or(&0.0));
        w += Duration::days(7);
    }
    Ok(Weekly { weeks, demand })
}

pub fn load_weather_weekly(conn: &Connection, include_forecast: bool) -> Vec<WeatherWeek> {
    let mut stmt = match conn.prepare("SELECT weather_date, temperature, rainfall, humidity, source FROM weather_data") {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let rows: Vec<(String, f64, f64, f64, String)> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
                r.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            ))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default();
    let mut groups: HashMap<NaiveDate, (f64, f64, f64, usize)> = HashMap::new();
    for (d, t, r, h, source) in rows {
        let is_forecast = source.to_uppercase().starts_with("BMKG");
        if is_forecast != include_forecast {
            continue;
        }
        if let Some(day) = parse_date(&d) {
            let wk = monday(day);
            let g = groups.entry(wk).or_insert((0.0, 0.0, 0.0, 0));
            g.0 += t; g.1 += r; g.2 += h; g.3 += 1;
        }
    }
    let mut out: Vec<WeatherWeek> = groups
        .into_iter()
        .map(|(week, (t, r, h, n))| WeatherWeek { week, iso_week: iso_week(week), temperature: t / n as f64, rainfall: r, humidity: h / n as f64 })
        .collect();
    out.sort_by_key(|w| w.week);
    out
}

pub fn build_dataset(conn: &Connection, medicine_id: i64, through: Option<NaiveDate>, weather_scenario: Option<&str>) -> Result<Bundle, InsufficientData> {
    let weekly = load_weekly(conn, medicine_id, through)?;
    if weekly.weeks.len() < 60 {
        return Err(InsufficientData(format!(
            "Data hanya {} pekan. Minimal 60 pekan diperlukan untuk membentuk lag tahunan; obat dengan riwayat lebih pendek tidak dapat dilatih dengan fitur lag_52 saat ini.",
            weekly.weeks.len()
        )));
    }
    let weather = load_weather_weekly(conn, false);
    let weather_map: HashMap<NaiveDate, &WeatherWeek> = weather.iter().map(|w| (w.week, w)).collect();
    let n = weekly.weeks.len();
    let last_week = *weekly.weeks.last().unwrap();
    let mut features = Vec::new();
    let mut y = Vec::new();
    let mut dates = Vec::new();
    let demand = &weekly.demand;
    for i in 0..n {
        let lag52_idx = i.checked_sub(52);
        let (lag52_ok, lag52_val) = match lag52_idx { Some(j) => (true, demand[j]), None => (false, 0.0) };
        if i < 12 || !lag52_ok { continue; }
        // roll_mean_12 requires 12 previous observations: i-12..i
        let slice_last = |k: usize| -> Vec<f64> { demand[i - k..i].to_vec() };
        let roll_mean = |k: usize| -> f64 { let s = slice_last(k); s.iter().sum::<f64>() / k as f64 };
        let l4 = slice_last(4);
        let mean4 = l4.iter().sum::<f64>() / 4.0;
        let var4: f64 = l4.iter().map(|v| (v - mean4).powi(2)).sum::<f64>() / 3.0;
        let roll_std_4 = var4.sqrt();
        let (lag52, _) = (lag52_val, 0);
        let _ = lag52;
        let d = weekly.weeks[i];
        let wk = iso_week(d) as f64;
        let month = d.month() as f64;
        let mut row: Vec<f64> = Vec::with_capacity(20);
        for lag in [1usize, 2, 3, 4, 5, 6, 7, 8] {
            row.push(demand[i - lag]);
        }
        row.push(lag52_val);
        row.push(roll_mean(4));
        row.push(roll_mean(8));
        row.push(roll_mean(12));
        row.push(roll_std_4);
        row.push(wk);
        row.push((2.0 * std::f64::consts::PI * wk / 52.0).sin());
        row.push((2.0 * std::f64::consts::PI * wk / 52.0).cos());
        row.push(month);
        if weather.is_empty() {
            row.push(24.0);
            row.push(0.0);
            row.push(82.0);
        } else {
            let prev_week = d - Duration::days(7);
            match weather_map.get(&prev_week) {
                Some(w) => {
                    row.push(w.temperature);
                    row.push(w.rainfall);
                    row.push(w.humidity);
                }
                None => continue, // dropna on weather
            }
        }
        features.push(row);
        y.push(demand[i]);
        dates.push(d);
    }
    if features.len() < 60 {
        return Err(InsufficientData(
            "Data bersih tidak mencukupi setelah pembentukan fitur dan penyelarasan cuaca pekan sebelumnya.".into(),
        ));
    }
    let scenario = weather_scenario.unwrap_or("normal_iklim").to_string();
    let forecast_weather = if scenario == "bmkg_forecast" { load_weather_weekly(conn, true) } else { vec![] };
    Ok(Bundle { features, y, dates, weekly, last_week, weather_weekly: weather, weather_scenario: scenario, forecast_weather_weekly: forecast_weather })
}

fn climatic_weather(weather: &[WeatherWeek], last_week: NaiveDate, target: NaiveDate) -> (f64, f64, f64) {
    let historical: Vec<&WeatherWeek> = weather.iter().filter(|w| w.week <= last_week).collect();
    if historical.is_empty() {
        return (24.0, 15.0, 82.0);
    }
    let iw = iso_week(target);
    let same: Vec<&&WeatherWeek> = historical.iter().filter(|w| w.iso_week == iw).collect();
    let chosen: Vec<&WeatherWeek> = if same.is_empty() { historical.clone() } else { same.into_iter().map(|w| *w).collect() };
    let n = chosen.len() as f64;
    (
        chosen.iter().map(|w| w.temperature).sum::<f64>() / n,
        chosen.iter().map(|w| w.rainfall).sum::<f64>() / n,
        chosen.iter().map(|w| w.humidity).sum::<f64>() / n,
    )
}

/// Build one feature row for recursive forecasting. `history` is the weekly demand
/// series ending at `target - 7 days`.
pub fn feature_row(history: &[f64], target: NaiveDate, bundle_last_week: NaiveDate, weather: &[WeatherWeek], _scenario: &str) -> Vec<f64> {
    let n = history.len();
    let mean_all = if n > 0 { history.iter().sum::<f64>() / n as f64 } else { 0.0 };
    let mut row = Vec::with_capacity(20);
    for lag in [1usize, 2, 3, 4, 5, 6, 7, 8, 52] {
        row.push(if n >= lag { history[n - lag] } else { mean_all });
    }
    for window in [4usize, 8, 12] {
        let start = n.saturating_sub(window);
        let slice = &history[start..];
        let mean = slice.iter().sum::<f64>() / slice.len().max(1) as f64;
        row.push(if slice.is_empty() { f64::NAN } else { mean });
    }
    let roll_std_4 = if n >= 4 {
        let s = &history[n - 4..];
        let mean = s.iter().sum::<f64>() / 4.0;
        (s.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / 3.0).sqrt()
    } else {
        0.0
    };
    row.push(roll_std_4);
    let wk = iso_week(target) as f64;
    row.push(wk);
    row.push((2.0 * std::f64::consts::PI * wk / 52.0).sin());
    row.push((2.0 * std::f64::consts::PI * wk / 52.0).cos());
    row.push(target.month() as f64);
    let previous_week = target - Duration::days(7);
    let (t, r, h) = climatic_weather(weather, bundle_last_week, previous_week);
    row.push(t);
    row.push(r);
    row.push(h);
    row
}

// ------------------------- Models -------------------------

#[derive(Clone)]
pub struct Tree {
    feature: Vec<Option<usize>>,
    threshold: Vec<f64>,
    left: Vec<usize>,
    right: Vec<usize>,
    value: Vec<f64>,
}

impl Tree {
    fn predict_one(&self, x: &[f64]) -> f64 {
        let mut node = 0usize;
        loop {
            match self.feature[node] {
                Some(f) => {
                    node = if x[f] <= self.threshold[node] { self.left[node] } else { self.right[node] };
                }
                None => return self.value[node],
            }
        }
    }
}

fn sse(indices: &[usize], y: &[f64]) -> f64 {
    if indices.is_empty() { return 0.0; }
    let mean = indices.iter().map(|&i| y[i]).sum::<f64>() / indices.len() as f64;
    indices.iter().map(|&i| (y[i] - mean).powi(2)).sum()
}

#[allow(clippy::too_many_arguments)]
fn build_tree(
    x: &[Vec<f64>],
    y: &[f64],
    indices: &[usize],
    depth: usize,
    max_depth: usize,
    min_samples_leaf: usize,
    max_features: usize,
    rng: &mut StdRng,
) -> Tree {
    let mut tree = Tree { feature: vec![None], threshold: vec![0.0], left: vec![0], right: vec![0], value: vec![0.0] };
    fn node(tree: &mut Tree, id: usize, x: &[Vec<f64>], y: &[f64], indices: &[usize], depth: usize, max_depth: usize, min_samples_leaf: usize, max_features: usize, rng: &mut StdRng) {
        let value = indices.iter().map(|&i| y[i]).sum::<f64>() / indices.len().max(1) as f64;
        tree.value[id] = value;
        if depth >= max_depth || indices.len() < 2 * min_samples_leaf {
            return;
        }
        let n_features = x[0].len();
        let mut feature_list: Vec<usize> = (0..n_features).collect();
        if max_features < n_features {
            feature_list.shuffle(rng);
            feature_list.truncate(max_features.max(1));
        }
        let parent_sse = sse(indices, y);
        let mut best_gain = 0.0f64;
        let mut best_feature = None;
        let mut best_threshold = 0.0f64;
        for &f in &feature_list {
            let mut sorted: Vec<usize> = indices.to_vec();
            sorted.sort_by(|&a, &b| x[a][f].partial_cmp(&x[b][f]).unwrap_or(std::cmp::Ordering::Equal));
            for k in min_samples_leaf..sorted.len().saturating_sub(min_samples_leaf - 1) {
                let a = x[sorted[k - 1]][f];
                let b = x[sorted[k]][f];
                if a == b { continue; }
                let threshold = (a + b) / 2.0;
                let left = &sorted[..k];
                let right = &sorted[k..];
                let gain = parent_sse - sse(left, y) - sse(right, y);
                if gain > best_gain + 1e-12 {
                    best_gain = gain;
                    best_feature = Some(f);
                    best_threshold = threshold;
                }
            }
        }
        let f = match best_feature { Some(f) => f, None => return };
        let (left_idx, right_idx): (Vec<usize>, Vec<usize>) = indices.iter().partition(|&&i| x[i][f] <= best_threshold);
        if left_idx.len() < min_samples_leaf || right_idx.len() < min_samples_leaf { return; }
        let l_id = tree.feature.len();
        tree.feature.push(None); tree.threshold.push(0.0); tree.left.push(0); tree.right.push(0); tree.value.push(0.0);
        let r_id = tree.feature.len();
        tree.feature.push(None); tree.threshold.push(0.0); tree.left.push(0); tree.right.push(0); tree.value.push(0.0);
        tree.feature[id] = Some(f);
        tree.threshold[id] = best_threshold;
        tree.left[id] = l_id;
        tree.right[id] = r_id;
        node(tree, l_id, x, y, &left_idx, depth + 1, max_depth, min_samples_leaf, max_features, rng);
        node(tree, r_id, x, y, &right_idx, depth + 1, max_depth, min_samples_leaf, max_features, rng);
    }
    let root_value = if indices.is_empty() { 0.0 } else { indices.iter().map(|&i| y[i]).sum::<f64>() / indices.len() as f64 };
    tree.value[0] = root_value;
    node(&mut tree, 0, x, y, indices, depth, max_depth, min_samples_leaf, max_features, rng);
    tree
}

pub enum Model {
    Linear { coef: Vec<f64>, intercept: f64 },
    Tree(Tree),
    Forest { trees: Vec<Tree>, importances: Vec<f64> },
}

impl Model {
    pub fn predict(&self, x: &[f64]) -> f64 {
        match self {
            Model::Linear { coef, intercept } => intercept + coef.iter().zip(x.iter()).map(|(c, v)| c * v).sum::<f64>(),
            Model::Tree(t) => t.predict_one(x),
            Model::Forest { trees, .. } => trees.iter().map(|t| t.predict_one(x)).sum::<f64>() / trees.len().max(1) as f64,
        }
    }
    pub fn feature_importances(&self, n_features: usize) -> Vec<f64> {
        match self {
            Model::Linear { coef, .. } => coef.iter().map(|c| c.abs()).collect(),
            Model::Tree(t) => tree_importances(t, n_features),
            Model::Forest { importances, .. } => importances.clone(),
        }
    }
}

fn tree_importances(t: &Tree, n_features: usize) -> Vec<f64> {
    // Weighted impurity decrease approximation using split gains on node values.
    let mut imp = vec![0.0; n_features];
    for id in 0..t.feature.len() {
        if let Some(f) = t.feature[id] {
            let l = t.left[id];
            let r = t.right[id];
            let diff = (t.value[l] - t.value[r]).abs();
            if f < n_features { imp[f] += diff; }
        }
    }
    imp
}

fn solve_linear(a: &mut [Vec<f64>], b: &mut [f64]) -> Option<Vec<f64>> {
    let n = b.len();
    for col in 0..n {
        let mut pivot = col;
        for row in col + 1..n {
            if a[row][col].abs() > a[pivot][col].abs() { pivot = row; }
        }
    if a[pivot][col].abs() < 1e-12 { return None; }
        a.swap(col, pivot);
        b.swap(col, pivot);
        let div = a[col][col];
        for j in col..n { a[col][j] /= div; }
        b[col] /= div;
        for row in 0..n {
            if row == col { continue; }
            let factor = a[row][col];
            if factor == 0.0 { continue; }
            for j in col..n { a[row][j] -= factor * a[col][j]; }
            b[row] -= factor * b[col];
        }
    }
    Some(b.to_vec())
}

pub fn fit_linear(x: &[Vec<f64>], y: &[f64]) -> Model {
    let p = x[0].len();
    let n = x.len() as f64;
    let mut means = vec![0.0; p];
    let mut ymean = 0.0;
    for row in x {
        for j in 0..p { means[j] += row[j]; }
    }
    for m in means.iter_mut() { *m /= n; }
    for v in y { ymean += v; }
    ymean /= n;
    let mut xtx = vec![vec![0.0; p]; p];
    let mut xty = vec![0.0; p];
    for (row, &target) in x.iter().zip(y.iter()) {
        let centered: Vec<f64> = (0..p).map(|j| row[j] - means[j]).collect();
        for i in 0..p {
            for j in 0..p { xtx[i][j] += centered[i] * centered[j]; }
            xty[i] += centered[i] * (target - ymean);
        }
    }
    for i in 0..p { xtx[i][i] += 1e-8; }
    let mut b = xty.clone();
    let coef = solve_linear(&mut xtx, &mut b).unwrap_or_else(|| vec![0.0; p]);
    let intercept = ymean - coef.iter().zip(means.iter()).map(|(c, m)| c * m).sum::<f64>();
    Model::Linear { coef, intercept }
}

pub struct ModelConfig {
    pub n_estimators: usize,
    pub max_depth: usize,
    pub min_samples_leaf: usize,
    pub random_state: u64,
    pub test_ratio: f64,
}

impl ModelConfig {
    pub fn from_value(v: &Value) -> Self {
        ModelConfig {
            n_estimators: as_i64(v, "n_estimators", 400).max(1) as usize,
            max_depth: as_i64(v, "max_depth", 4).max(0) as usize,
            min_samples_leaf: as_i64(v, "min_samples_leaf", 3).max(1) as usize,
            random_state: as_i64(v, "random_state", 42) as u64,
            test_ratio: v.get("test_ratio").and_then(|x| x.as_f64()).unwrap_or(0.2),
        }
    }
}

pub fn build_model(name: &str, x: &[Vec<f64>], y: &[f64], cfg: &ModelConfig, n_estimators_override: Option<usize>) -> Model {
    let n_features = x[0].len();
    let indices: Vec<usize> = (0..x.len()).collect();
    let mut rng = StdRng::seed_from_u64(cfg.random_state);
    match name {
        "decision_tree" => {
            let depth = if cfg.max_depth == 0 { 10 } else { cfg.max_depth };
            Model::Tree(build_tree(x, y, &indices, 0, depth, cfg.min_samples_leaf, n_features, &mut rng))
        }
        "random_forest" => {
            let n_trees = n_estimators_override.unwrap_or(cfg.n_estimators);
            let depth = if cfg.max_depth == 0 { 1000 } else { cfg.max_depth };
            let max_features = ((n_features as f64).sqrt().floor() as usize).max(1);
            let mut trees = Vec::with_capacity(n_trees);
            let mut importances = vec![0.0f64; n_features];
            for _ in 0..n_trees {
                let mut sample = Vec::with_capacity(x.len());
                for _ in 0..x.len() {
                    sample.push(rng.gen_range(0..x.len()));
                }
                let t = build_tree(x, y, &sample, 0, depth, cfg.min_samples_leaf, max_features, &mut rng);
                for (j, imp) in tree_importances(&t, n_features).into_iter().enumerate() { importances[j] += imp; }
                trees.push(t);
            }
            for v in importances.iter_mut() { *v /= n_trees.max(1) as f64; }
            Model::Forest { trees, importances }
        }
        _ => fit_linear(x, y),
    }
}

// ------------------------- Metrics -------------------------

pub fn compute_metrics(actual: &[f64], predicted: &[f64]) -> Value {
    let n = actual.len();
    if n == 0 {
        return json!({"mae": 0.0, "rmse": 0.0, "mape": null, "wape": null, "mape_zero_actual": 0, "accuracy_indikatif": null});
    }
    let pred: Vec<f64> = predicted.iter().map(|v| v.max(0.0)).collect();
    let mae: f64 = actual.iter().zip(pred.iter()).map(|(a, p)| (a - p).abs()).sum::<f64>() / n as f64;
    let mse: f64 = actual.iter().zip(pred.iter()).map(|(a, p)| (a - p).powi(2)).sum::<f64>() / n as f64;
    let rmse = mse.sqrt();
    let nonzero: Vec<usize> = (0..n).filter(|&i| actual[i] > 0.0).collect();
    let zero_count = n - nonzero.len();
    let mape = if nonzero.is_empty() {
        None
    } else {
        let m = nonzero.iter().map(|&i| ((actual[i] - pred[i]) / actual[i]).abs()).sum::<f64>() / nonzero.len() as f64;
        Some(m * 100.0)
    };
    let total_actual: f64 = actual.iter().sum();
    let wape = if total_actual > 0.0 {
        Some(actual.iter().zip(pred.iter()).map(|(a, p)| (a - p).abs()).sum::<f64>() / total_actual * 100.0)
    } else { None };
    json!({
        "mae": py_round(mae, 2),
        "rmse": py_round(rmse, 2),
        "mape": mape.map(|m| py_round(m, 2)),
        "wape": wape.map(|w| py_round(w, 2)),
        "mape_zero_actual": zero_count,
        "accuracy_indikatif": wape.map(|w| py_round((100.0 - w).max(0.0), 2)),
    })
}

// ------------------------- Backtest helpers -------------------------

pub fn conformal_offsets(residuals: &[f64], coverage: f64) -> (f64, f64) {
    let mut values: Vec<f64> = residuals.to_vec();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = values.len();
    if n == 0 { return (0.0, 0.0); }
    let alpha = 1.0 - coverage;
    let k_low = (((n + 1) as f64 * (alpha / 2.0)).floor() as usize).max(1);
    let k_high = (((n + 1) as f64 * (1.0 - alpha / 2.0)).ceil() as usize).min(n);
    (values[k_low - 1], values[k_high - 1])
}

pub fn monotonic_offsets(pairs: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    let mut result = Vec::with_capacity(pairs.len());
    let mut widest = 0.0f64;
    for (mut low, mut high) in pairs {
        let width = high - low;
        if width < widest {
            let expand = (widest - width) / 2.0;
            low -= expand;
            high += expand;
        }
        widest = widest.max(high - low);
        result.push((low, high));
    }
    result
}

pub fn forecast_recursive(bundle: &Bundle, horizon: usize, model: &Model, start: NaiveDate) -> (Vec<NaiveDate>, Vec<f64>) {
    let mut history = bundle.weekly.demand.clone();
    let mut dates = Vec::with_capacity(horizon);
    let mut preds = Vec::with_capacity(horizon);
    for step in 0..horizon {
        let target = start + Duration::weeks(step as i64);
        let row = feature_row(&history, target, bundle.last_week, &bundle.weather_weekly, &bundle.weather_scenario);
        let value = model.predict(&row).max(0.0);
        preds.push(value);
        dates.push(target);
        history.push(value);
    }
    (dates, preds)
}

pub struct TrainResult {
    pub primary: String,
    pub requested: String,
    pub selection_basis: String,
    pub metrics: Value,
    pub validation_metrics: Value,
    pub baseline: Value,
    pub backtest_dates: Vec<NaiveDate>,
    pub backtest_actual: Vec<f64>,
    pub backtest_predicted: Vec<f64>,
    pub recursive_backtest: Option<Value>,
    pub interval_method: String,
    pub forecast_dates: Vec<NaiveDate>,
    pub forecast_predicted: Vec<f64>,
    pub forecast_lower: Vec<f64>,
    pub forecast_upper: Vec<f64>,
    pub feature_importance: Vec<Value>,
    pub train_size: usize,
    pub validation_size: usize,
    pub test_size: usize,
    pub train_start: NaiveDate,
    pub train_end: NaiveDate,
}

fn wape_opt(actual: &[f64], predicted: &[f64]) -> Option<f64> {
    let total: f64 = actual.iter().map(|v| v.abs()).sum();
    if total <= 0.0 { return None; }
    Some(py_round(actual.iter().zip(predicted.iter()).map(|(a, p)| (a - p).abs()).sum::<f64>() / total * 100.0, 2))
}

pub fn train_and_evaluate(bundle: &Bundle, cfg: &ModelConfig, horizon: usize, start_date: Option<NaiveDate>, requested: &str) -> Result<TrainResult, String> {
    let n = bundle.features.len();
    if n < 64 {
        return Err("Data fitur tidak cukup untuk pemisahan latih/validasi/uji kronologis (minimal 64 baris).".into());
    }
    let x = &bundle.features;
    let y = &bundle.y;
    let mut test_size = ((n as f64 * cfg.test_ratio).round() as usize).max(8);
    test_size = test_size.min((n - 40) / 2);
    if test_size < 8 {
        return Err("Data tidak cukup untuk membentuk data validasi dan uji kronologis.".into());
    }
    let validation_size = test_size;
    let test_range = n - test_size..n;
    let val_range = n - test_size - validation_size..n - test_size;
    let train_core_end = n - test_size - validation_size;
    let train_range = 0..n - test_size;

    let y_test = y[test_range.clone()].to_vec();
    let y_val = y[val_range.clone()].to_vec();
    let seasonal_naive = |rows: &[Vec<f64>]| -> Vec<f64> { rows.iter().map(|r| r[8].max(0.0)).collect() };

    let mut validation_metrics = serde_json::Map::new();
    for name in MODEL_NAMES {
        let model = build_model(name, &x[0..train_core_end], &y[0..train_core_end], cfg, None);
        let pred: Vec<f64> = x[val_range.clone()].iter().map(|r| model.predict(r).max(0.0)).collect();
        validation_metrics.insert(name.to_string(), compute_metrics(&y_val, &pred));
    }
    validation_metrics.insert(
        BASELINE_NAME.to_string(),
        compute_metrics(&y_val, &seasonal_naive(&x[val_range.clone()])),
    );

    let (primary, selection_basis) = if requested == "auto" {
        let mut best: Option<(f64, f64, String)> = None;
        for name in MODEL_NAMES {
            let vm = &validation_metrics[name];
            let wape = vm.get("wape").and_then(|v| v.as_f64()).unwrap_or(f64::INFINITY);
            let mae = vm.get("mae").and_then(|v| v.as_f64()).unwrap_or(f64::INFINITY);
            let better = match &best {
                None => true,
                Some((bw, bm, _)) => wape < *bw || (wape == *bw && mae < *bm),
            };
            if better { best = Some((wape, mae, name.to_string())); }
        }
        (best.map(|b| b.2).unwrap_or_else(|| "random_forest".into()), "validation_wape".to_string())
    } else {
        (requested.to_string(), "manual".to_string())
    };

    let mut metrics = serde_json::Map::new();
    let mut trained: HashMap<String, Model> = HashMap::new();
    let mut test_predictions: HashMap<String, Vec<f64>> = HashMap::new();
    for name in MODEL_NAMES {
        let model = build_model(name, &x[train_range.clone()], &y[train_range.clone()], cfg, None);
        let pred: Vec<f64> = x[test_range.clone()].iter().map(|r| model.predict(r).max(0.0)).collect();
        let mut m = compute_metrics(&y_test, &pred);
        m["validation_wape"] = validation_metrics[name].get("wape").cloned().unwrap_or(Value::Null);
        m["validation_mae"] = validation_metrics[name].get("mae").cloned().unwrap_or(Value::Null);
        metrics.insert(name.to_string(), m);
        test_predictions.insert(name.to_string(), pred);
        trained.insert(name.to_string(), model);
    }
    let base_pred = seasonal_naive(&x[test_range.clone()]);
    let mut base_m = compute_metrics(&y_test, &base_pred);
    base_m["validation_wape"] = validation_metrics[BASELINE_NAME].get("wape").cloned().unwrap_or(Value::Null);
    base_m["validation_mae"] = validation_metrics[BASELINE_NAME].get("mae").cloned().unwrap_or(Value::Null);
    metrics.insert(BASELINE_NAME.to_string(), base_m.clone());
    test_predictions.insert(BASELINE_NAME.to_string(), base_pred.clone());

    let primary_metrics = metrics[&primary].clone();
    let primary_wape = primary_metrics.get("wape").and_then(|v| v.as_f64());
    let base_wape = base_m.get("wape").and_then(|v| v.as_f64());
    let baseline = json!({
        "name": BASELINE_NAME,
        "label": model_label(BASELINE_NAME),
        "validation_metrics": validation_metrics[BASELINE_NAME],
        "test_metrics": base_m,
        "primary_beats_baseline_test": primary_wape.is_some() && base_wape.is_some() && primary_wape.unwrap() < base_wape.unwrap(),
    });

    // Recursive rolling-origin backtest.
    let steps = horizon.clamp(1, 12);
    let test_start = bundle.dates[test_range.start];
    let last_week = bundle.last_week;
    let candidates: Vec<NaiveDate> = bundle.dates.iter().cloned()
        .filter(|d| *d >= test_start && *d + Duration::days(7 * (steps as i64 - 1)) <= last_week && bundle.weekly.weeks.contains(d))
        .collect();
    let mut recursive: Option<Value> = None;
    let backtest_estimators = if primary == "random_forest" { Some(cfg.n_estimators.min(100)) } else { None };
    if candidates.len() >= 8 {
        let step_weeks = (candidates.len() / 24).max(1);
        let origins: Vec<NaiveDate> = candidates.iter().step_by(step_weeks).cloned().collect();
        let mut actual_rows: Vec<Vec<f64>> = Vec::new();
        let mut predicted_rows: Vec<Vec<f64>> = Vec::new();
        let mut baseline_rows: Vec<Vec<f64>> = Vec::new();
        let mut used_origins: Vec<NaiveDate> = Vec::new();
        for origin in &origins {
            let train_end = bundle.dates.iter().position(|d| d >= origin).unwrap_or(bundle.dates.len());
            if train_end < 40 { continue; }
            let model = build_model(&primary, &x[..train_end], &y[..train_end], cfg, backtest_estimators);
            let hist_end = bundle.weekly.weeks.iter().position(|d| d >= origin).unwrap_or(bundle.weekly.weeks.len());
            let sub_bundle = Bundle {
                features: bundle.features[..train_end].to_vec(),
                y: bundle.y[..train_end].to_vec(),
                dates: bundle.dates[..train_end].to_vec(),
                weekly: Weekly { weeks: bundle.weekly.weeks[..hist_end].to_vec(), demand: bundle.weekly.demand[..hist_end].to_vec() },
                last_week: *origin - Duration::days(7),
                weather_weekly: bundle.weather_weekly.iter().filter(|w| w.week < *origin).cloned().collect(),
                weather_scenario: "normal_iklim".into(),
                forecast_weather_weekly: vec![],
            };
            let (_dates, preds) = forecast_recursive(&sub_bundle, steps, &model, *origin);
            let mut act = Vec::new();
            let mut base = Vec::new();
            let mut ok = true;
            for i in 0..steps {
                let target = *origin + Duration::days(7 * i as i64);
                match bundle.weekly.weeks.iter().position(|d| *d == target) {
                    Some(idx) => act.push(bundle.weekly.demand[idx]),
                    None => { ok = false; break; }
                }
                let ly = target - Duration::days(7 * 52);
                base.push(bundle.weekly.weeks.iter().position(|d| *d == ly).map(|idx| bundle.weekly.demand[idx]).unwrap_or(f64::NAN));
            }
            if !ok { continue; }
            actual_rows.push(act);
            predicted_rows.push(preds);
            baseline_rows.push(base);
            used_origins.push(*origin);
        }
        if used_origins.len() >= 8 {
            let m = used_origins.len();
            let residuals: Vec<Vec<f64>> = (0..m).map(|r| (0..steps).map(|c| actual_rows[r][c] - predicted_rows[r][c]).collect()).collect();
            let split = (m / 2).max(1);
            let mut final_pairs = Vec::new();
            let mut holdout_pairs = Vec::new();
            for i in 0..steps {
                let col: Vec<f64> = (0..m).map(|r| residuals[r][i]).collect();
                let col_half: Vec<f64> = (0..split).map(|r| residuals[r][i]).collect();
                final_pairs.push(conformal_offsets(&col, 0.95));
                holdout_pairs.push(conformal_offsets(&col_half, 0.95));
            }
            let final_offsets = monotonic_offsets(final_pairs);
            let holdout_offsets = monotonic_offsets(holdout_pairs);
            let mut per_horizon = Vec::new();
            let mut covered_total = 0i64;
            let mut evaluated_total = 0i64;
            for i in 0..steps {
                let (low, high) = holdout_offsets[i];
                let mut covered_count = 0i64;
                let mut evaluated = 0i64;
                for r in split..m {
                    let a = actual_rows[r][i];
                    let p = predicted_rows[r][i];
                    if a >= p + low && a <= p + high { covered_count += 1; }
                    evaluated += 1;
                }
                covered_total += covered_count;
                evaluated_total += evaluated;
                let act_col: Vec<f64> = (0..m).map(|r| actual_rows[r][i]).collect();
                let pred_col: Vec<f64> = (0..m).map(|r| predicted_rows[r][i]).collect();
                let base_pairs: (Vec<f64>, Vec<f64>) = (0..m).filter(|&r| !baseline_rows[r][i].is_nan()).map(|r| (actual_rows[r][i], baseline_rows[r][i])).unzip();
                per_horizon.push(json!({
                    "step": i + 1,
                    "wape": wape_opt(&act_col, &pred_col),
                    "baseline_wape": if base_pairs.0.is_empty() { None } else { wape_opt(&base_pairs.0, &base_pairs.1) },
                    "mae": py_round(residuals.iter().map(|r| r[i].abs()).sum::<f64>() / m as f64, 2),
                    "coverage_holdout": if evaluated > 0 { Some(py_round(covered_count as f64 / evaluated as f64, 4)) } else { None },
                    "interval_width": py_round(final_offsets[i].1 - final_offsets[i].0, 2),
                    "lower_offset": py_round(final_offsets[i].0, 2),
                    "upper_offset": py_round(final_offsets[i].1, 2),
                }));
            }
            let all_actual: Vec<f64> = actual_rows.iter().flatten().cloned().collect();
            let all_pred: Vec<f64> = predicted_rows.iter().flatten().cloned().collect();
            let mut all_base_pairs: (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
            for r in 0..m {
                for c in 0..steps {
                    if !baseline_rows[r][c].is_nan() {
                        all_base_pairs.0.push(actual_rows[r][c]);
                        all_base_pairs.1.push(baseline_rows[r][c]);
                    }
                }
            }
            let total_abs: f64 = all_pred.iter().sum();
            let recursive_value = json!({
                "available": true,
                "method": "rolling_origin_recursive",
                "horizon_evaluated": steps,
                "origins": used_origins.len(),
                "origin_step_weeks": step_weeks,
                "first_origin": used_origins[0].format("%Y-%m-%d").to_string(),
                "last_origin": used_origins[used_origins.len() - 1].format("%Y-%m-%d").to_string(),
                "nominal_coverage": 0.95,
                "calibration_origins": split,
                "evaluation_origins": used_origins.len() - split,
                "weather_scenario_backtest": "normal_iklim",
                "per_horizon": per_horizon,
                "aggregate": {
                    "wape": wape_opt(&all_actual, &all_pred),
                    "baseline_wape": if all_base_pairs.0.is_empty() { None } else { wape_opt(&all_base_pairs.0, &all_base_pairs.1) },
                    "mae": py_round(residuals.iter().flatten().map(|v| v.abs()).sum::<f64>() / (m * steps) as f64, 2),
                    "coverage_holdout": if evaluated_total > 0 { Some(py_round(covered_total as f64 / evaluated_total as f64, 4)) } else { None },
                },
                "calibration": {
                    "method": "split_conformal_signed_residual_per_horizon",
                    "lower_offsets": final_offsets.iter().map(|(l, _)| py_round(*l, 2)).collect::<Vec<_>>(),
                    "upper_offsets": final_offsets.iter().map(|(_, h)| py_round(*h, 2)).collect::<Vec<_>>(),
                },
                "note": "WAPE rekursif menilai prakiraan multi-pekan seperti produksi (prediksi masuk kembali sebagai lag), sehingga wajar lebih besar daripada WAPE uji satu-langkah. Cakupan interval diukur pada paruh origin terakhir dengan kalibrasi dari paruh pertama.",
                "model_name": primary.clone(),
                "backtest_n_estimators": if primary == "random_forest" { Value::from(backtest_estimators.unwrap_or(0)) } else { Value::Null },
            });
            let _ = total_abs;
            recursive = Some(recursive_value);
        }
    }

    // Forecast
    let final_model = build_model(&primary, x, y, cfg, None);
    let start = start_date.unwrap_or_else(|| bundle.last_week + Duration::days(7));
    let (forecast_dates, forecast_predicted) = forecast_recursive(bundle, horizon, &final_model, start);
    let one_step_residuals: Vec<f64> = y_test.iter().zip(test_predictions[&primary].iter()).map(|(a, p)| a - p).collect();
    let (offsets, interval_method) = match &recursive {
        Some(r) if r.get("available").and_then(|v| v.as_bool()) == Some(true) => {
            let cal = &r["calibration"];
            let lower: Vec<f64> = cal["lower_offsets"].as_array().cloned().unwrap_or_default().iter().map(|v| v.as_f64().unwrap_or(0.0)).collect();
            let upper: Vec<f64> = cal["upper_offsets"].as_array().cloned().unwrap_or_default().iter().map(|v| v.as_f64().unwrap_or(0.0)).collect();
            let mut pairs: Vec<(f64, f64)> = lower.iter().cloned().zip(upper.iter().cloned()).collect();
            while pairs.len() < horizon { pairs.push(*pairs.last().unwrap()); }
            (monotonic_offsets(pairs[..horizon].to_vec()), "split_conformal_signed_residual_per_horizon".to_string())
        }
        _ => {
            let (low, high) = conformal_offsets(&one_step_residuals, 0.95);
            let pairs: Vec<(f64, f64)> = (1..=horizon).map(|step| (low * (step as f64).sqrt(), high * (step as f64).sqrt())).collect();
            (monotonic_offsets(pairs), "fallback_conformal_one_step_scaled_sqrt_horizon".to_string())
        }
    };
    let forecast_lower: Vec<f64> = forecast_predicted.iter().enumerate().map(|(i, v)| (v + offsets[i].0).max(0.0)).collect();
    let forecast_upper: Vec<f64> = forecast_predicted.iter().enumerate().map(|(i, v)| v + offsets[i].1).collect();

    let raw = final_model.feature_importances(x[0].len());
    let total: f64 = raw.iter().sum();
    let total = if total == 0.0 { 1.0 } else { total };
    let mut pairs: Vec<(usize, f64)> = raw.iter().enumerate().map(|(i, v)| (i, py_round(v / total, 4))).collect();
    pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let feature_importance: Vec<Value> = pairs
        .into_iter()
        .map(|(i, v)| json!({"feature": FEATURE_COLUMNS[i], "label": feature_label(FEATURE_COLUMNS[i]), "importance": v}))
        .collect();

    let _ = &trained;
    let backtest_predicted = test_predictions[&primary].clone();
    Ok(TrainResult {
        primary,
        requested: requested.to_string(),
        selection_basis,
        metrics: Value::Object(metrics),
        validation_metrics: Value::Object(validation_metrics),
        baseline,
        backtest_dates: bundle.dates[test_range.clone()].to_vec(),
        backtest_actual: y_test.clone(),
        backtest_predicted,
        recursive_backtest: recursive,
        interval_method,
        forecast_dates,
        forecast_predicted,
        forecast_lower,
        forecast_upper,
        feature_importance,
        train_size: train_range.len(),
        validation_size,
        test_size,
        train_start: bundle.dates[train_range.start],
        train_end: bundle.dates[train_range.end - 1],
    })
}

