//! Import wizard: preview, mapping, validation, commit, template, history.
use crate::api::recompute_demand_stats;
use crate::auth::sensitive;
use crate::export::csv_response;
use crate::util::*;
use axum::extract::{Multipart, Path as AxPath, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{NaiveDate, NaiveDateTime};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_UPLOAD_MB: usize = 20;

fn required(kind: &str) -> &'static [&'static str] {
    match kind {
        "sales" => &["sale_date", "medicine_code", "quantity"],
        "weather" => &["weather_date", "temperature", "rainfall", "humidity"],
        "medicines" => &["code", "name", "price"],
        "inventory" => &["medicine_code", "system_stock", "physical_stock"],
        _ => &[],
    }
}

fn fields(kind: &str) -> Vec<&'static str> {
    match kind {
        "sales" => vec!["sale_date", "medicine_code", "quantity", "unit_price", "transaction_code"],
        "weather" => vec!["weather_date", "temperature", "rainfall", "humidity"],
        "medicines" => vec!["code", "name", "price", "category", "unit", "min_stock", "safety_stock", "cost_price", "is_priority"],
        "inventory" => vec!["medicine_code", "system_stock", "physical_stock", "last_opname_date"],
        _ => vec![],
    }
}

fn aliases() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("sale_date", vec!["sale_date", "tanggal transaksi", "week", "pekan", "tanggal", "tgl", "date", "tanggal penjualan"]),
        ("medicine_code", vec!["medicine_code", "kode obat", "kode", "code", "kode barang", "kode_obat"]),
        ("medicine_name", vec!["medicine_name", "nama obat", "nama", "name", "nama_obat"]),
        ("quantity", vec!["quantity", "jumlah", "qty", "terjual", "kuantitas", "jumlah terjual", "qty terjual"]),
        ("unit_price", vec!["unit_price", "harga satuan", "harga", "price", "harga_satuan"]),
        ("transaction_code", vec!["transaction_code", "id transaksi", "no transaksi", "kode transaksi", "transaction"]),
        ("weather_date", vec!["weather_date", "tanggal", "tgl", "date"]),
        ("temperature", vec!["temperature", "suhu", "suhu rata-rata", "temp"]),
        ("rainfall", vec!["rainfall", "curah hujan", "hujan", "rain"]),
        ("humidity", vec!["humidity", "kelembapan", "kelembaban", "humidity (%)"]),
        ("is_priority", vec!["is_priority", "prioritas"]),
        ("cost_price", vec!["cost_price", "harga beli"]),
        ("code", vec!["code", "kode", "kode obat", "kode_obat"]),
        ("name", vec!["name", "nama", "nama obat", "nama_obat"]),
        ("category", vec!["category", "kategori"]),
        ("unit", vec!["unit", "satuan"]),
        ("price", vec!["price", "harga", "harga satuan"]),
        ("min_stock", vec!["min_stock", "minimum stok", "stok minimum", "min stok"]),
        ("safety_stock", vec!["safety_stock", "stok pengaman", "safety stok"]),
        ("system_stock", vec!["system_stock", "stok sistem", "stok_sistem"]),
        ("physical_stock", vec!["physical_stock", "stok fisik", "stok_fisik"]),
        ("last_opname_date", vec!["last_opname_date", "tanggal opname", "tgl opname"]),
    ]
}

fn slug(v: &str) -> String {
    let re = Regex::new(r"[^a-z0-9]+").unwrap();
    re.replace_all(&v.to_lowercase(), " ").trim().to_string()
}

fn suggest_mapping(columns: &[String]) -> Map<String, Value> {
    let normalized: HashMap<String, &String> = columns.iter().map(|c| (slug(c), c)).collect();
    let mut mapping = Map::new();
    for (target, list) in aliases() {
        for alias in list {
            if let Some(col) = normalized.get(&slug(alias)) {
                mapping.insert(target.to_string(), json!(col));
                break;
            }
        }
    }
    mapping
}

pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    fn col_index(&self, name: &str) -> Option<usize> { self.columns.iter().position(|c| c == name) }
    fn get<'a>(&self, row: &'a [String], col: Option<usize>) -> &'a str {
        col.and_then(|i| row.get(i)).map(|s| s.as_str()).unwrap_or("")
    }
}

fn parse_csv(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let first_line = text.lines().next().unwrap_or("");
    let counts = [(';', first_line.matches(';').count()), (',', first_line.matches(',').count()), ('\t', first_line.matches('\t').count())];
    let delim = counts.iter().max_by_key(|c| c.1).map(|c| c.0).unwrap_or(',');
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') { field.push('"'); chars.next(); } else { in_quotes = false; }
            } else { field.push(c); }
        } else if c == '"' && field.is_empty() {
            in_quotes = true;
        } else if c == delim {
            current.push(std::mem::take(&mut field));
        } else if c == '\n' {
            current.push(std::mem::take(&mut field));
            records.push(std::mem::take(&mut current));
        } else if c == '\r' {
            // skip
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !current.is_empty() {
        current.push(field);
        records.push(current);
    }
    records.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    if records.is_empty() { return (vec![], vec![]); }
    let columns: Vec<String> = records.remove(0).iter().map(|c| c.trim().to_string()).collect();
    let rows = records.into_iter().map(|mut r| { r.resize(columns.len(), String::new()); r.truncate(columns.len()); r }).collect();
    (columns, rows)
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn col_ref_index(reference: &str) -> usize {
    let mut n = 0usize;
    for c in reference.chars() {
        if c.is_ascii_alphabetic() { n = n * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1); } else { break; }
    }
    n.saturating_sub(1)
}

fn parse_xlsx(path: &Path) -> Result<Table, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| "Excel rusak atau format tidak sesuai.".to_string())?;
    let mut total_size = 0u64;
    for i in 0..archive.len() {
        if let Ok(f) = archive.by_index(i) { total_size += f.size(); }
    }
    if total_size > 128 * 1024 * 1024 { return Err("Isi Excel terlalu besar. Pisahkan menjadi beberapa berkas.".into()); }
    let mut read_entry = |name: &str| -> String {
        match archive.by_name(name) {
            Ok(mut f) => { let mut s = String::new(); let _ = f.read_to_string(&mut s); s }
            Err(_) => String::new(),
        }
    };
    let shared_xml = read_entry("xl/sharedStrings.xml");
    let mut shared: Vec<String> = Vec::new();
    if !shared_xml.is_empty() {
        let mut rest = shared_xml.as_str();
        while let Some(pos) = rest.find("<si>") {
            let after = &rest[pos + 4..];
            let end = after.find("</si>").unwrap_or(after.len());
            let block = &after[..end];
            let mut text = String::new();
            let mut b = block;
            while let Some(tp) = b.find("<t") {
                let a = &b[tp..];
                if let Some(gt) = a.find('>') {
                    let after_gt = &a[gt + 1..];
                    let close = after_gt.find("</t>").unwrap_or(after_gt.len());
                    text.push_str(&xml_unescape(&after_gt[..close]));
                    b = &after_gt[close..];
                } else { break; }
            }
            shared.push(text);
            rest = &after[end..];
        }
    }
    let sheet_xml = {
        let s = read_entry("xl/worksheets/sheet1.xml");
        if s.is_empty() { read_entry("xl/worksheets/sheet2.xml") } else { s }
    };
    if sheet_xml.is_empty() { return Err("Excel rusak atau format tidak sesuai.".into()); }
    let mut matrix: Vec<Vec<String>> = Vec::new();
    let mut rest = sheet_xml.as_str();
    while let Some(pos) = rest.find("<row") {
        let after = &rest[pos..];
        let gt = match after.find('>') { Some(g) => g, None => break };
        if after[..gt].ends_with('/') { rest = &after[gt + 1..]; matrix.push(vec![]); continue; }
        let body_start = gt + 1;
        let end = after[body_start..].find("</row>").map(|e| body_start + e).unwrap_or(after.len());
        let block = &after[body_start..end];
        let mut cells: Vec<(usize, String)> = Vec::new();
        let mut b = block;
        while let Some(cp) = b.find("<c ") {
            let cblock = &b[cp..];
            let cgt = match cblock.find('>') { Some(g) => g, None => break };
            let open_tag = &cblock[..cgt];
            let is_self_closing = open_tag.ends_with('/');
            let (inner, next) = if is_self_closing { ("", &cblock[cgt + 1..]) } else {
                match cblock[cgt + 1..].find("</c>") { Some(ce) => (&cblock[cgt + 1..cgt + 1 + ce], &cblock[cgt + 1 + ce + 4..]), None => ("", &cblock[cgt + 1..]) }
            };
            let reference = Regex::new(r#"r="([A-Za-z]+[0-9]+)""#).unwrap().captures(open_tag).map(|c| c[1].to_string()).unwrap_or_default();
            let idx = if reference.is_empty() { cells.len() } else { col_ref_index(&reference) };
            let cell_type = Regex::new(r#"t="([^"]+)""#).unwrap().captures(open_tag).map(|c| c[1].to_string()).unwrap_or_default();
            let raw_v = inner.find("<v>").and_then(|v| inner[v + 3..].find("</v>").map(|e| inner[v + 3..v + 3 + e].to_string())).unwrap_or_default();
            let value = if cell_type == "s" { raw_v.parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default() }
                else if cell_type == "inlineStr" { inner.find("<t").and_then(|tp| inner[tp..].find('>').map(|g| { let a = &inner[tp + g + 1..]; let e = a.find("</t>").unwrap_or(a.len()); xml_unescape(&a[..e]) })).unwrap_or_default() }
                else { xml_unescape(&raw_v) };
            cells.push((idx, value));
            b = next;
        }
        let width = cells.iter().map(|c| c.0 + 1).max().unwrap_or(0);
        let mut row = vec![String::new(); width];
        for (i, v) in cells { if i < row.len() { row[i] = v; } }
        matrix.push(row);
        rest = &after[end..];
    }
    matrix.retain(|r| r.iter().any(|v| !v.trim().is_empty()));
    if matrix.is_empty() { return Ok(Table { columns: vec![], rows: vec![] }); }
    let columns: Vec<String> = matrix.remove(0).into_iter().map(|c| c.trim().to_string()).collect();
    let rows: Vec<Vec<String>> = matrix.into_iter().map(|mut r| { r.resize(columns.len(), String::new()); r.truncate(columns.len()); r }).collect();
    Ok(Table { columns, rows })
}

fn read_table(path: &Path) -> ApiResult<Table> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let table = if ext == "csv" {
        let bytes = std::fs::read(path).map_err(|e| unprocessable(format!("Berkas tidak dapat dibaca: {e}")))?;
        let bytes = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { bytes[3..].to_vec() } else { bytes };
        let text = match String::from_utf8(bytes.clone()) { Ok(t) => t, Err(_) => bytes.iter().map(|b| *b as char).collect() };
        let (columns, rows) = parse_csv(&text);
        Table { columns, rows }
    } else if ext == "xlsx" {
        parse_xlsx(path).map_err(unprocessable)?
    } else {
        return Err(unprocessable("Berkas tidak dapat dibaca: format .xls tidak didukung. Gunakan CSV atau XLSX."));
    };
    if table.columns.len() > 150 || table.rows.len() * table.columns.len() > 2_000_000 {
        return Err(unprocessable("Terlalu banyak kolom atau sel. Kurangi ukuran tabel."));
    }
    let unique: HashSet<&String> = table.columns.iter().collect();
    if unique.len() != table.columns.len() {
        return Err(unprocessable("Nama kolom tidak boleh sama."));
    }
    Ok(table)
}

pub fn to_float(value: &str) -> Result<f64, ()> {
    let mut text = value.trim().to_string();
    if text.is_empty() { return Ok(0.0); }
    text = text.replace("Rp", "").replace(' ', "");
    if text.contains(',') && text.contains('.') {
        if text.rfind(',') > text.rfind('.') {
            text = text.replace('.', "").replace(',', ".");
        } else {
            text = text.replace(',', "");
        }
    } else if text.contains(',') {
        text = text.replace(',', ".");
    }
    let result: f64 = text.parse().map_err(|_| ())?;
    if !result.is_finite() || result.abs() > 1e15 { return Err(()); }
    Ok(result)
}

fn whole(value: &str) -> Result<i64, ()> {
    let n = to_float(value)?;
    if n.fract() != 0.0 || n < 0.0 || n > 2147483647.0 { return Err(()); }
    Ok(n as i64)
}

fn to_date(value: &str) -> Option<NaiveDate> {
    let text = value.trim();
    if text.is_empty() { return None; }
    if let Ok(d) = NaiveDate::parse_from_str(text, "%Y-%m-%d") { return Some(d); }
    // Excel serial date
    if let Ok(n) = text.parse::<f64>() {
        if (1.0..=80000.0).contains(&n) {
            let base = NaiveDate::from_ymd_opt(1899, 12, 30).unwrap();
            return Some(base + chrono::Duration::days(n.trunc() as i64));
        }
    }
    let cleaned = text.split(['T', ' ']).next().unwrap_or(text);
    for fmt in ["%Y-%m-%d", "%Y/%m/%d", "%d/%m/%Y", "%d-%m-%Y", "%d.%m.%Y", "%d %b %Y", "%d %B %Y", "%b %d %Y", "%m/%d/%Y", "%Y%m%d"] {
        if let Ok(d) = NaiveDate::parse_from_str(cleaned, fmt) { return Some(d); }
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%d/%m/%Y %H:%M:%S"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(text, fmt) { return Some(dt.date()); }
    }
    None
}

#[derive(Clone)]
struct Med {
    id: i64,
    code: String,
    price: f64,
}

fn load_lookup(conn: &Connection) -> HashMap<String, Med> {
    let mut map = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id, code, COALESCE(price,0) FROM medicines") {
        if let Ok(rows) = stmt.query_map([], |r| Ok(Med { id: r.get(0)?, code: r.get(1)?, price: r.get(2)? })) {
            for m in rows.flatten() { map.insert(m.code.to_lowercase(), m); }
        }
    }
    map
}

struct Clean {
    sale_date: Option<NaiveDate>,
    medicine: Option<Med>,
    quantity: i64,
    unit_price: f64,
    transaction_code: String,
    weather_date: Option<NaiveDate>,
    temperature: f64,
    rainfall: f64,
    humidity: f64,
    code: String,
    name: String,
    category: String,
    unit: String,
    price: f64,
    min_stock: i64,
    safety_stock: i64,
    cost_price: f64,
    is_priority: bool,
    system_stock: i64,
    physical_stock: i64,
    last_opname_date: Option<NaiveDate>,
}

impl Default for Clean {
    fn default() -> Self {
        Clean { sale_date: None, medicine: None, quantity: 0, unit_price: 0.0, transaction_code: String::new(), weather_date: None, temperature: 0.0, rainfall: 0.0, humidity: 0.0, code: String::new(), name: String::new(), category: String::new(), unit: String::new(), price: 0.0, min_stock: 0, safety_stock: 0, cost_price: 0.0, is_priority: false, system_stock: 0, physical_stock: 0, last_opname_date: None }
    }
}

fn validate_row(kind: &str, row: &HashMap<String, String>, lookup: &HashMap<String, Med>) -> Result<Clean, String> {
    let get = |k: &str| row.get(k).map(|s| s.as_str()).unwrap_or("");
    for key in required(kind) {
        if get(key).trim().is_empty() { return Err(format!("Nilai {key} wajib diisi.")); }
    }
    let mut c = Clean::default();
    match kind {
        "sales" => {
            let sale_date = to_date(get("sale_date")).ok_or("Tanggal tidak valid.")?;
            let code = get("medicine_code").trim().to_string();
            let med = lookup.get(&code.to_lowercase()).cloned().ok_or_else(|| format!("Kode obat '{code}' tidak terdaftar."))?;
            let quantity = whole(get("quantity")).map_err(|_| "Jumlah harus berupa bilangan bulat positif.")?;
            if quantity <= 0 { return Err("Jumlah harus lebih dari nol.".into()); }
            let price_src = if get("unit_price").trim().is_empty() { med.price.to_string() } else { get("unit_price").to_string() };
            let price = to_float(&price_src).map_err(|_| "Harga satuan tidak valid.")?;
            if price < 0.0 { return Err("Harga tidak boleh negatif.".into()); }
            c.sale_date = Some(sale_date); c.medicine = Some(med); c.quantity = quantity; c.unit_price = price;
            c.transaction_code = get("transaction_code").trim().to_string();
        }
        "weather" => {
            let wd = to_date(get("weather_date")).ok_or("Tanggal cuaca tidak valid.")?;
            let t = to_float(get("temperature")).map_err(|_| "Nilai cuaca harus berupa angka.")?;
            let r = to_float(get("rainfall")).map_err(|_| "Nilai cuaca harus berupa angka.")?;
            let h = to_float(get("humidity")).map_err(|_| "Nilai cuaca harus berupa angka.")?;
            if !(-10.0..=60.0).contains(&t) { return Err("Suhu di luar rentang wajar (-10 sampai 60 °C).".into()); }
            if !(0.0..=100.0).contains(&h) { return Err("Kelembapan harus 0-100%.".into()); }
            if r < 0.0 { return Err("Curah hujan tidak boleh negatif.".into()); }
            c.weather_date = Some(wd); c.temperature = t; c.rainfall = r; c.humidity = h;
        }
        "medicines" => {
            let code = get("code").trim().to_string();
            let name = get("name").trim().to_string();
            if code.is_empty() { return Err("Kode obat wajib diisi.".into()); }
            if name.is_empty() { return Err("Nama obat wajib diisi.".into()); }
            let price = to_float(get("price")).map_err(|_| "Harga/stok minimum tidak valid.")?;
            let min_stock = whole(if get("min_stock").trim().is_empty() { "0" } else { get("min_stock") }).map_err(|_| "Harga/stok minimum tidak valid.")?;
            let safety_stock = whole(if get("safety_stock").trim().is_empty() { "0" } else { get("safety_stock") }).map_err(|_| "Harga/stok minimum tidak valid.")?;
            let cost = to_float(if get("cost_price").trim().is_empty() { "0" } else { get("cost_price") }).map_err(|_| "Harga/stok minimum tidak valid.")?;
            if price < 0.0 || cost < 0.0 { return Err("Harga/stok minimum tidak valid.".into()); }
            c.code = code; c.name = name;
            c.category = if get("category").trim().is_empty() { "Umum".into() } else { get("category").trim().to_string() };
            c.unit = if get("unit").trim().is_empty() { "Strip".into() } else { get("unit").trim().to_string() };
            c.price = price; c.min_stock = min_stock; c.safety_stock = safety_stock; c.cost_price = cost;
            let p = get("is_priority").trim().to_lowercase();
            c.is_priority = ["1", "ya", "true", "yes"].contains(&p.as_str());
        }
        "inventory" => {
            let code = get("medicine_code").trim().to_string();
            let med = lookup.get(&code.to_lowercase()).cloned().ok_or_else(|| format!("Kode obat '{code}' tidak terdaftar."))?;
            let sys = whole(get("system_stock")).map_err(|_| "Stok harus berupa angka bulat.")?;
            let phys = whole(get("physical_stock")).map_err(|_| "Stok harus berupa angka bulat.")?;
            let raw_op = get("last_opname_date");
            if !raw_op.trim().is_empty() && to_date(raw_op).is_none() { return Err("Tanggal opname tidak valid.".into()); }
            if sys < 0 || phys < 0 { return Err("Stok tidak boleh negatif.".into()); }
            c.medicine = Some(med); c.system_stock = sys; c.physical_stock = phys;
            c.last_opname_date = if raw_op.trim().is_empty() { None } else { to_date(raw_op) };
        }
        _ => {}
    }
    Ok(c)
}

fn row_map(table: &Table, mapping: &Map<String, Value>, row: &[String], kind: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for f in fields(kind) {
        if let Some(col) = mapping.get(f).and_then(|v| v.as_str()) {
            if let Some(idx) = table.col_index(col) {
                out.insert(f.to_string(), row.get(idx).cloned().unwrap_or_default());
            }
        }
    }
    out
}

fn sale_code(c: &Clean, index: usize) -> String {
    if !c.transaction_code.is_empty() { return c.transaction_code.clone(); }
    let med = c.medicine.as_ref();
    format!(
        "IMP-{}-{}-{:05}-{}-{}",
        c.sale_date.map(|d| d.format("%Y%m%d").to_string()).unwrap_or_default(),
        med.map(|m| m.code.clone()).unwrap_or_default(), index, c.quantity, c.unit_price as i64
    )
}

fn existing_sale_keys(conn: &Connection, table: &Table, mapping: &Map<String, Value>, lookup: &HashMap<String, Med>) -> HashSet<(String, i64)> {
    let mut result = HashSet::new();
    let mut codes: Vec<(String, i64)> = Vec::new();
    for (i, row) in table.rows.iter().enumerate() {
        let rmap = row_map(table, mapping, row, "sales");
        if let Ok(c) = validate_row("sales", &rmap, lookup) {
            codes.push((sale_code(&c, i), c.medicine.as_ref().map(|m| m.id).unwrap_or(0)));
        }
    }
    for (code, med_id) in codes {
        let exists: Option<i64> = conn.query_row("SELECT id FROM sales WHERE transaction_code = ?1 AND medicine_id = ?2", params![code, med_id], |r| r.get(0)).optional().ok().flatten();
        if exists.is_some() { result.insert((code, med_id)); }
    }
    result
}

fn fmt_summary_value(n: f64) -> String {
    let s = format!("{n:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    let (int_part, frac) = match s.split_once('.') { Some((a, b)) => (a.to_string(), Some(b.to_string())), None => (s, None) };
    let (sign, digits) = if let Some(r) = int_part.strip_prefix('-') { ("-", r.to_string()) } else { ("", int_part) };
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    match frac { Some(f) => format!("{sign}{out}.{f}"), None => format!("{sign}{out}") }
}

fn inspect(conn: &Connection, table: &Table, kind: &str, mapping: &Map<String, Value>, lookup: &HashMap<String, Med>) -> Value {
    let mut seen_codes: HashSet<(String, i64)> = if kind == "sales" { existing_sale_keys(conn, table, mapping, lookup) } else { HashSet::new() };
    let mut seen_dates: HashSet<NaiveDate> = HashSet::new();
    if kind == "weather" {
        if let Ok(mut stmt) = conn.prepare("SELECT weather_date FROM weather_data") {
            if let Ok(rs) = stmt.query_map([], |r| r.get::<_, String>(0)) { for s in rs.flatten() { if let Some(d) = parse_date(&s) { seen_dates.insert(d); } } }
        }
    }
    let mut seen_codes_upper: HashSet<String> = lookup.keys().cloned().collect();
    let mut stock: HashMap<i64, (i64, i64, Option<String>)> = HashMap::new();
    if kind == "inventory" {
        if let Ok(mut stmt) = conn.prepare("SELECT medicine_id, COALESCE(system_stock,0), COALESCE(physical_stock,0), last_opname_date FROM inventory") {
            if let Ok(rs) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<String>>(3)?))) {
                for (mid, sys, phys, op) in rs.flatten() { stock.insert(mid, (sys, phys, op)); }
            }
        }
    }
    let (mut valid, mut invalid, mut duplicates) = (0i64, 0i64, 0i64);
    let (mut units, mut amount) = (0.0f64, 0.0f64);
    let mut errors: Vec<Value> = Vec::new();
    let mut dates: Vec<NaiveDate> = Vec::new();
    for (i, row) in table.rows.iter().enumerate() {
        let rmap = row_map(table, mapping, row, kind);
        let c = match validate_row(kind, &rmap, lookup) {
            Ok(c) => c,
            Err(e) => {
                invalid += 1;
                if errors.len() < 20 { errors.push(json!({"row": i + 2, "message": e})); }
                continue;
            }
        };
        if kind == "inventory" {
            let med_id = c.medicine.as_ref().unwrap().id;
            let old = stock.get(&med_id).cloned().unwrap_or((0, 0, None));
            let op = c.last_opname_date.map(|d| d.format("%Y-%m-%d").to_string()).or(old.2.clone());
            let new = (c.system_stock, c.physical_stock, op);
            if old == new { duplicates += 1; continue; }
            stock.insert(med_id, new.clone());
            units += new.1 as f64;
            amount += (new.1 - new.0) as f64;
        } else {
            match kind {
                "sales" => {
                    let key = (sale_code(&c, i), c.medicine.as_ref().unwrap().id);
                    if seen_codes.contains(&key) { duplicates += 1; continue; }
                    seen_codes.insert(key);
                    units += c.quantity as f64;
                    amount += py_round(c.unit_price * c.quantity as f64, 2);
                    if let Some(d) = c.sale_date { dates.push(d); }
                }
                "weather" => {
                    let d = c.weather_date.unwrap();
                    if seen_dates.contains(&d) { duplicates += 1; continue; }
                    seen_dates.insert(d);
                    dates.push(d);
                    amount += c.rainfall;
                }
                _ => {
                    let key = c.code.to_lowercase();
                    if seen_codes_upper.contains(&key) { duplicates += 1; continue; }
                    seen_codes_upper.insert(key);
                    units += c.is_priority as i64 as f64;
                }
            }
        }
        valid += 1;
    }
    let mut summary = match kind {
        "sales" => format!("{} unit  ·  Nilai penjualan Rp {}", fmt_summary_value(units), fmt_summary_value(amount)),
        "inventory" => format!("Stok fisik {} unit  ·  Selisih {} unit", fmt_summary_value(units), fmt_summary_value(amount)),
        "medicines" => format!("{valid} obat baru  ·  {} obat prioritas", units as i64),
        _ => format!("{valid} hari  ·  Total hujan {} mm", fmt_summary_value(amount)),
    };
    if !dates.is_empty() {
        let min = dates.iter().min().unwrap();
        let max = dates.iter().max().unwrap();
        summary.push_str(&format!("  ·  {} – {}", min.format("%d/%m/%Y"), max.format("%d/%m/%Y")));
    }
    if valid == 0 { summary = "Belum ada baris baru yang siap disimpan.".to_string(); }
    json!({"valid_preview": valid, "invalid": invalid, "duplicates": duplicates, "error_preview": errors, "summary": summary})
}

fn mapped(mapping_json: &str, table: &Table, kind: &str) -> ApiResult<Map<String, Value>> {
    let err = || unprocessable("Pilih kolom berbeda untuk setiap isian.");
    let data: Value = serde_json::from_str(mapping_json).map_err(|_| err())?;
    let obj = data.as_object().ok_or_else(err)?;
    let allowed = fields(kind);
    let mut values_seen: HashSet<&str> = HashSet::new();
    for (k, v) in obj {
        let s = v.as_str().ok_or_else(err)?;
        if !allowed.contains(&k.as_str()) || !table.columns.iter().any(|c| c == s) { return Err(err()); }
        if !values_seen.insert(s) { return Err(err()); }
    }
    Ok(obj.clone())
}

fn staged(st: &AppState, token: &str, admin_id: i64, kind: &str) -> ApiResult<PathBuf> {
    let re = Regex::new(r"^[a-f0-9]{32}$").unwrap();
    if !re.is_match(token) { return Err(bad("Kode unggahan tidak valid.")); }
    let prefix = format!("{token}-{admin_id}-{kind}.");
    if let Ok(rd) = std::fs::read_dir(&st.upload_dir) {
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd.flatten().filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?.to_string();
            if name.starts_with(&prefix) { std::fs::metadata(&p).ok().and_then(|m| m.modified().ok()).map(|t| (t, p)) } else { None }
        }).collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some((modified, path)) = files.into_iter().next() {
            if let Ok(age) = modified.elapsed() { if age.as_secs() <= 3600 { return Ok(path); } }
        }
    }
    Err(not_found("Pratinjau berakhir. Pilih berkas kembali."))
}

async fn read_multipart(mut multipart: Multipart) -> ApiResult<(HashMap<String, String>, Option<(String, Vec<u8>)>)> {
    let mut texts: HashMap<String, String> = HashMap::new();
    let mut file: Option<(String, Vec<u8>)> = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if name == "file" {
            let fname = field.file_name().unwrap_or("").to_string();
            let data = field.bytes().await.map_err(|e| bad(format!("Gagal membaca berkas: {e}")))?;
            file = Some((fname, data.to_vec()));
        } else if let Ok(text) = field.text().await {
            texts.insert(name, text);
        }
    }
    Ok((texts, file))
}

pub async fn template(State(_st): State<Shared>, AxPath(kind): AxPath<String>) -> Response {
    let examples: HashMap<&str, (&str, &str)> = HashMap::from([
        ("medicines", ("code,name,category,unit,price,min_stock,safety_stock", "OBT-001,Contoh Obat,Umum,Tablet,2500,20,10")),
        ("sales", ("sale_date,medicine_code,quantity,unit_price,transaction_code", "2026-01-05,OBT-001,12,2500,T-001")),
        ("inventory", ("medicine_code,system_stock,physical_stock,last_opname_date", "OBT-001,120,118,2026-01-05")),
        ("weather", ("weather_date,temperature,rainfall,humidity", "2026-01-05,27.1,12.5,84")),
    ]);
    match examples.get(kind.as_str()) {
        Some((cols, rec)) => {
            let columns: Vec<String> = cols.split(',').map(|s| s.to_string()).collect();
            let row: Vec<Value> = rec.split(',').map(|s| json!(s)).collect();
            csv_response(&columns, &[row], &format!("Template_{kind}"))
        }
        None => (axum::http::StatusCode::NOT_FOUND, Json(json!({"detail": "Jenis template tidak dikenal."}))).into_response(),
    }
}

pub async fn preview(State(st): State<Shared>, headers: HeaderMap, multipart: Multipart) -> ApiResult<Json<Value>> {
    let (texts, file) = read_multipart(multipart).await?;
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    sensitive(admin.id, "import_preview")?;
    let mut import_type = texts.get("import_type").cloned().unwrap_or_default();
    let mapping_json = texts.get("mapping_json").cloned().unwrap_or_default();
    if import_type != "auto" && !["sales", "weather", "medicines", "inventory"].contains(&import_type.as_str()) {
        return Err(bad("Jenis data tidak dikenal."));
    }
    let (filename, content) = file.ok_or_else(|| bad("Berkas wajib diunggah."))?;
    let ext = Path::new(&filename).extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if !["csv", "xlsx", "xls"].contains(&ext.as_str()) { return Err(bad("Pilih berkas CSV, XLS, atau XLSX.")); }
    if content.len() > MAX_UPLOAD_MB * 1024 * 1024 { return Err(bad(format!("Maksimal {MAX_UPLOAD_MB} MB."))); }
    let token = uuid::Uuid::new_v4().simple().to_string();
    let temp_path = st.upload_dir.join(format!("{token}.{ext}"));
    std::fs::write(&temp_path, &content).map_err(|e| ApiError::new(500, e.to_string()))?;
    let result = (|| -> ApiResult<Json<Value>> {
        let table = read_table(&temp_path)?;
        if table.rows.is_empty() || table.rows.len() > 50000 {
            return Err(unprocessable("Berkas harus memuat 1 sampai 50.000 baris data."));
        }
        let columns = table.columns.clone();
        let suggested = suggest_mapping(&columns);
        let options = ["medicines", "sales", "weather", "inventory"];
        let matches: Vec<&str> = options.iter().filter(|k| required(k).iter().all(|f| suggested.contains_key(*f))).map(|k| *k).collect();
        let ambiguous = import_type == "auto" && matches.len() > 1;
        if import_type == "auto" {
            import_type = matches.first().map(|s| s.to_string()).unwrap_or_else(|| {
                options.iter().max_by(|a, b| {
                    let score = |k: &str| required(k).iter().filter(|f| suggested.contains_key(**f)).count() as f64 / required(k).len() as f64;
                    score(a).partial_cmp(&score(b)).unwrap_or(std::cmp::Ordering::Equal)
                }).unwrap_or(&"medicines").to_string()
            });
        }
        let kind = import_type.clone();
        let mapping: Map<String, Value> = if !mapping_json.is_empty() { mapped(&mapping_json, &table, &kind)? } else {
            let mut m = Map::new();
            for f in fields(&kind) { if let Some(v) = suggested.get(f) { m.insert(f.to_string(), v.clone()); } }
            m
        };
        let missing: Vec<&str> = required(&kind).iter().filter(|k| !mapping.contains_key(**k)).copied().collect();
        let lookup = load_lookup(&conn);
        let mut result = if missing.is_empty() {
            inspect(&conn, &table, &kind, &mapping, &lookup)
        } else {
            json!({"valid_preview": 0, "error_preview": [], "invalid": 0, "duplicates": 0, "summary": "Lengkapi kolom wajib untuk mengolah data."})
        };
        let re_uncertain = Regex::new(r"(?i)pembelian|purchase|retur|opname|mutasi|stok|stock").unwrap();
        let uncertain_sales = kind == "sales" && mapping_json.is_empty() && (
            re_uncertain.is_match(&filename) || columns.iter().any(|c| {
                let s = slug(c);
                ["jenis", "jenis transaksi", "tipe transaksi", "status", "tr stat", "pembelian", "retur"].contains(&s.as_str())
            })
        );
        let obj = result.as_object_mut().unwrap();
        obj.insert("autosave_safe".into(), json!(!(ambiguous || uncertain_sales)));
        obj.insert("file_token".into(), json!(token));
        obj.insert("file_name".into(), json!(filename));
        obj.insert("import_type".into(), json!(kind));
        obj.insert("columns".into(), json!(columns));
        obj.insert("mapping".into(), Value::Object(mapping));
        obj.insert("required".into(), json!(required(&kind)));
        obj.insert("fields".into(), json!(fields(&kind)));
        obj.insert("missing".into(), json!(missing));
        obj.insert("total_rows".into(), json!(table.rows.len()));
        let sample: Vec<Value> = table.rows.iter().take(8).map(|r| {
            let mut m = Map::new();
            for (i, c) in columns.iter().enumerate() { m.insert(c.clone(), json!(r.get(i).cloned().unwrap_or_default())); }
            Value::Object(m)
        }).collect();
        obj.insert("sample_rows".into(), json!(sample));
        let staged_name = st.upload_dir.join(format!("{token}-{}-{}{}", admin.id, kind, if ext.is_empty() { ".csv".to_string() } else { format!(".{ext}") }));
        std::fs::rename(&temp_path, &staged_name).map_err(|e| ApiError::new(500, e.to_string()))?;
        Ok(Json(result))
    })();
    let _ = std::fs::remove_file(&temp_path);
    result
}

pub async fn discard(State(st): State<Shared>, headers: HeaderMap, AxPath((kind, token)): AxPath<(String, String)>) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let admin = auth_user(&st, &conn, &headers)?;
    require_admin(&admin)?;
    if !["sales", "weather", "medicines", "inventory"].contains(&kind.as_str()) { return Err(bad("Jenis data tidak dikenal.")); }
    let path = staged(&st, &token, admin.id, &kind)?;
    let _ = std::fs::remove_file(&path);
    Ok(Json(json!({"ok": true})))
}

pub async fn commit(State(st): State<Shared>, headers: HeaderMap, multipart: Multipart) -> ApiResult<Json<Value>> {
    let (texts, _file) = read_multipart(multipart).await?;
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    require_admin(&user)?;
    let file_token = texts.get("file_token").cloned().unwrap_or_default();
    let kind = texts.get("import_type").cloned().unwrap_or_default();
    if !["sales", "weather", "medicines", "inventory"].contains(&kind.as_str()) { return Err(bad("Jenis import tidak dikenal.")); }
    let mapping_json = texts.get("mapping_json").cloned().unwrap_or_default();
    let skip_duplicates = texts.get("skip_duplicates").map(|v| !(v == "false" || v == "0" || v == "False")).unwrap_or(true);
    let automatic = texts.get("automatic").map(|v| v == "true" || v == "1" || v == "True").unwrap_or(false);
    let original_name = texts.get("original_name").cloned().unwrap_or_default();
    let path = staged(&st, &file_token, user.id, &kind)?;
    let table = read_table(&path)?;
    let mapping = mapped(&mapping_json, &table, &kind)?;
    if !required(&kind).iter().all(|k| mapping.get(*k).and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false)) {
        return Err(unprocessable("Kolom wajib belum lengkap."));
    }
    let mut lookup = load_lookup(&conn);
    sensitive(user.id, "import_commit")?;
    let batch_code = format!("IMP-{}-{}", chrono::Local::now().format("%Y%m%d%H%M%S"), &file_token[..file_token.len().min(8)]);
    let mut seen_codes = if kind == "sales" { existing_sale_keys(&conn, &table, &mapping, &lookup) } else { HashSet::new() };
    let mut seen_dates: HashSet<NaiveDate> = HashSet::new();
    let now = db_now();
    let (mut inserted, mut skipped): (i64, i64) = (0, 0);
    let mut errors: Vec<Value> = Vec::new();
    let mut affected: Vec<i64> = Vec::new();
    let _ = conn.execute_batch("BEGIN IMMEDIATE");
    let op = (|| -> rusqlite::Result<()> {
        for (i, row) in table.rows.iter().enumerate() {
            let rmap = row_map(&table, &mapping, row, &kind);
            let c = match validate_row(&kind, &rmap, &lookup) {
                Ok(c) => c,
                Err(e) => {
                    if errors.len() < 100 { errors.push(json!({"row": i + 2, "message": e})); }
                    skipped += 1;
                    continue;
                }
            };
            match kind.as_str() {
                "sales" => {
                    let med = c.medicine.clone().unwrap();
                    let code = sale_code(&c, i);
                    let key = (code.clone(), med.id);
                    if seen_codes.contains(&key) { skipped += 1; continue; }
                    seen_codes.insert(key);
                    affected.push(med.id);
                    conn.execute(
                        "INSERT INTO sales (transaction_code, sale_date, medicine_id, quantity, unit_price, total_price, is_demo, source, created_by, created_at)
                         VALUES (?1,?2,?3,?4,?5,?6,0,'import',?7,?8)",
                        params![code, c.sale_date.unwrap().format("%Y-%m-%d").to_string(), med.id, c.quantity, c.unit_price, py_round(c.quantity as f64 * c.unit_price, 2), user.id, now],
                    )?;
                    inserted += 1;
                }
                "weather" => {
                    let d = c.weather_date.unwrap();
                    let dstr = d.format("%Y-%m-%d").to_string();
                    let exists: Option<i64> = conn.query_row("SELECT id FROM weather_data WHERE weather_date = ?1", params![dstr], |r| r.get(0)).optional()?;
                    if seen_dates.contains(&d) || exists.is_some() { skipped += 1; continue; }
                    seen_dates.insert(d);
                    conn.execute("INSERT INTO weather_data (weather_date, temperature, rainfall, humidity, source, is_demo, updated_at) VALUES (?1,?2,?3,?4,'Import berkas',0,?5)",
                        params![dstr, c.temperature, c.rainfall, c.humidity, now])?;
                    inserted += 1;
                }
                "medicines" => {
                    if lookup.contains_key(&c.code.to_lowercase()) { skipped += 1; continue; }
                    conn.execute(
                        "INSERT INTO medicines (code, name, category, unit, price, cost_price, min_stock, safety_stock, avg_weekly_demand, stock_thresholds_auto, lead_time_days, purchase_unit, is_priority, is_demo, is_active, created_at, updated_at)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,0,?9,7,?4,?10,0,1,?11,?11)",
                        params![c.code, c.name, c.category, c.unit, c.price, c.cost_price, c.min_stock, c.safety_stock, if c.min_stock == 0 && c.safety_stock == 0 { 1 } else { 0 }, c.is_priority, now],
                    )?;
                    let new_id = conn.last_insert_rowid();
                    conn.execute("INSERT INTO inventory (medicine_id, system_stock, physical_stock, updated_at) VALUES (?1,0,0,?2)", params![new_id, now])?;
                    lookup.insert(c.code.to_lowercase(), Med { id: new_id, code: c.code.clone(), price: c.price });
                    inserted += 1;
                }
                "inventory" => {
                    let med = c.medicine.clone().unwrap();
                    let inv: Option<(i64, i64, Option<String>)> = conn.query_row("SELECT COALESCE(system_stock,0), COALESCE(physical_stock,0), last_opname_date FROM inventory WHERE medicine_id = ?1", params![med.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
                    let (old_sys, old_phys, old_op) = match inv {
                        Some(v) => v,
                        None => { conn.execute("INSERT INTO inventory (medicine_id, system_stock, physical_stock, updated_at) VALUES (?1,0,0,?2)", params![med.id, now])?; (0, 0, None) }
                    };
                    let op_str = c.last_opname_date.map(|d| d.format("%Y-%m-%d").to_string());
                    if automatic && old_op.is_some() {
                        let old_date = old_op.as_deref().and_then(parse_date);
                        let new_date = c.last_opname_date;
                        if new_date.is_none() || match (old_date, new_date) { (Some(o), Some(n)) => n < o, _ => false } { skipped += 1; continue; }
                    }
                    if skip_duplicates && old_sys == c.system_stock && old_phys == c.physical_stock && (op_str.is_none() || old_op == op_str) { skipped += 1; continue; }
                    let before = old_phys;
                    conn.execute("UPDATE inventory SET system_stock = ?1, physical_stock = ?2, last_opname_date = COALESCE(?3, last_opname_date), updated_at = ?4 WHERE medicine_id = ?5",
                        params![c.system_stock, c.physical_stock, op_str, now, med.id])?;
                    conn.execute("INSERT INTO inventory_movements (medicine_id, movement_date, stock_before, stock_after, change_type, quantity_change, user_id, note) VALUES (?1,?2,?3,?4,'import',?5,?6,?7)",
                        params![med.id, now, before, c.physical_stock, c.physical_stock - before, user.id, format!("Import stok {batch_code}")])?;
                    inserted += 1;
                }
                _ => {}
            }
        }
        Ok(())
    })();
    if let Err(e) = op {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(ApiError::new(500, e.to_string()));
    }
    if !affected.is_empty() {
        let mut ids = affected.clone();
        ids.sort();
        ids.dedup();
        recompute_demand_stats(&conn, Some(&ids));
    }
    let clean_name = {
        let base = original_name.replace('\\', "/");
        let name = base.rsplit('/').next().unwrap_or("").to_string();
        let name: String = name.chars().take(200).collect();
        if name.is_empty() { path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string() } else { name }
    };
    conn.execute(
        "INSERT INTO import_batches (batch_code, import_type, file_name, total_rows, inserted_rows, skipped_rows, errors_json, user_id, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![batch_code, kind, clean_name, table.rows.len() as i64, inserted, skipped, Value::Array(errors.clone()).to_string(), user.id, now],
    ).map_err(|e| { let _ = conn.execute_batch("ROLLBACK"); ApiError::new(500, e.to_string()) })?;
    log_activity(&conn, Some(user.id), "import", &format!("Import {kind} selesai: {inserted} baris masuk, {skipped} dilewati."), Some("import"), None);
    notify(&conn, "import", "Import data selesai", &format!("{inserted} baris {kind} berhasil diimpor, {skipped} dilewati."), if inserted > 0 { "success" } else { "warning" }, None);
    let _ = conn.execute_batch("COMMIT");
    let _ = std::fs::remove_file(&path);
    Ok(Json(json!({
        "batch_code": batch_code, "import_type": kind, "total_rows": table.rows.len(),
        "inserted": inserted, "skipped": skipped, "errors": errors,
    })))
}

pub async fn sync_operational(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    require_admin(&user)?;
    sensitive(user.id, "sync_operational")?;
    Err(unprocessable("Arsip unggahan operasional tidak ditemukan. Unggah arsip terlebih dahulu, atau gunakan menu Import Data."))
}

pub async fn history(State(st): State<Shared>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let conn = st.db.lock().unwrap();
    let user = auth_user(&st, &conn, &headers)?;
    require_admin(&user)?;
    let mut stmt = conn.prepare("SELECT id, batch_code, import_type, file_name, total_rows, inserted_rows, skipped_rows, created_at FROM import_batches ORDER BY created_at DESC LIMIT 30").map_err(|e| ApiError::new(500, e.to_string()))?;
    let rows: Vec<Value> = stmt.query_map([], |r| Ok(json!({
        "id": r.get::<_, i64>(0)?, "batch_code": r.get::<_, String>(1)?, "import_type": r.get::<_, Option<String>>(2)?, "file_name": r.get::<_, Option<String>>(3)?,
        "total_rows": r.get::<_, Option<i64>>(4)?, "inserted_rows": r.get::<_, Option<i64>>(5)?, "skipped_rows": r.get::<_, Option<i64>>(6)?,
        "created_at": r.get::<_, Option<String>>(7)?.as_deref().map(iso_from_db),
    }))).map_err(|e| ApiError::new(500, e.to_string()))?.flatten().collect();
    Ok(Json(json!(rows)))
}

fn _use(_: &AppState) {}
