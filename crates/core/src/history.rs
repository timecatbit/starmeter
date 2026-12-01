//! Permanent per-request history index with periodic archiving: collects normalized non-PII request records from each
//! source's local SQLite index into `<state_dir>/history-archive.sqlite3`, moves rows older than 30 days into
//! `archived_requests` once every 24 hours, and keeps every hot and archived record queryable across tool, keyword,
//! date, and archive filters.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::database::{self, Database, Mode, Value};
use crate::files;
use crate::harness;
use crate::json::{Json, Object};
use crate::tally::transaction;
use crate::{Fallible, object};

/// Rows older than this move from the hot `requests` table into `archived_requests`.
pub const ARCHIVE_AGE_SECS: f64 = 30.0 * 86_400.0;
/// Periodic archive runs at most once per day automatically.
pub const ARCHIVE_INTERVAL_SECS: f64 = 86_400.0;
/// Default minimum interval between background sync passes.
const SYNC_THROTTLE_SECS: f64 = 3.0;
/// Overlap window when incrementally syncing by timestamp so out-of-order writes aren't missed.
const WATERMARK_OVERLAP_SECS: f64 = 120.0;
/// Bumped when enrichment logic changes (v2: compute Claude API cost estimates when canonical.cost is NULL).
const HISTORY_SYNC_VERSION: &str = "2";
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS requests(
    id TEXT PRIMARY KEY,
    ts REAL NOT NULL,
    source TEXT NOT NULL,
    agent TEXT,
    model TEXT NOT NULL,
    requested_model TEXT,
    provider TEXT,
    account TEXT,
    protocol TEXT,
    auth TEXT,
    input INTEGER NOT NULL,
    output INTEGER NOT NULL,
    cached INTEGER NOT NULL,
    writes INTEGER NOT NULL,
    cost REAL,
    ms REAL,
    ttft_ms REAL,
    status INTEGER,
    project TEXT
);
CREATE INDEX IF NOT EXISTS requests_ts ON requests(ts DESC);
CREATE INDEX IF NOT EXISTS requests_source_ts ON requests(source, ts DESC);
CREATE TABLE IF NOT EXISTS archived_requests(
    id TEXT PRIMARY KEY,
    ts REAL NOT NULL,
    source TEXT NOT NULL,
    agent TEXT,
    model TEXT NOT NULL,
    requested_model TEXT,
    provider TEXT,
    account TEXT,
    protocol TEXT,
    auth TEXT,
    input INTEGER NOT NULL,
    output INTEGER NOT NULL,
    cached INTEGER NOT NULL,
    writes INTEGER NOT NULL,
    cost REAL,
    ms REAL,
    ttft_ms REAL,
    status INTEGER,
    project TEXT
);
CREATE INDEX IF NOT EXISTS archived_requests_ts ON archived_requests(ts DESC);
CREATE INDEX IF NOT EXISTS archived_requests_source_ts ON archived_requests(source, ts DESC);
";

const INSERT_HOT: &str = "INSERT OR REPLACE INTO requests VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
const INSERT_ARCHIVE: &str = "INSERT OR REPLACE INTO archived_requests VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";

#[derive(Clone, Debug, Default)]
pub struct HistoryQuery {
    pub limit: usize,
    pub offset: usize,
    pub before_ts: Option<f64>,
    pub before_id: Option<String>,
    pub source: Option<String>,
    pub q: Option<String>,
    /// `"all"` (default: hot + archived), `"recent"` (hot 30d only), or `"archived"` (>30d only).
    pub scope: String,
    pub since: Option<f64>,
    pub until: Option<f64>,
}

impl HistoryQuery {
    pub fn normalized(&self) -> Self {
        let limit = if self.limit == 0 { DEFAULT_LIMIT } else { self.limit.min(MAX_LIMIT) };
        let scope = match self.scope.as_str() {
            "recent" | "archived" => self.scope.clone(),
            _ => "all".to_string(),
        };
        let source = self.source.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != "all").map(String::from);
        let q = self.q.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let before_ts = self.before_ts.filter(|v| v.is_finite());
        let before_id = self.before_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        Self {
            limit,
            offset: self.offset,
            before_ts,
            before_id,
            source,
            q,
            scope,
            since: self.since,
            until: self.until,
        }
    }
}

pub fn db_path(state_dir: &Path) -> PathBuf {
    state_dir.join("history-archive.sqlite3")
}

fn open_rw(state_dir: &Path) -> Fallible<Database> {
    files::make_directory(state_dir, 0o700)?;
    let path = db_path(state_dir);
    let db = Database::open(&path, 10.0, Mode::ReadWrite)?;
    files::owner_only(&path);
    let _ = db.execute("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;");
    db.execute(SCHEMA)?;
    Ok(db)
}

fn open_ro(state_dir: &Path) -> Option<Database> {
    let path = db_path(state_dir);
    if !path.is_file() {
        return None;
    }
    Database::open(&path, 5.0, Mode::ReadOnly).ok()
}

fn meta_f64(db: &Database, key: &str) -> Option<f64> {
    db.first("SELECT value FROM meta WHERE key=?", &[Value::Text(key.to_string())])
        .ok()
        .flatten()
        .and_then(|row| database::text(&row[0]).and_then(|s| s.parse::<f64>().ok()))
}

fn set_meta(db: &Database, key: &str, value: &str) -> Fallible<()> {
    db.run(
        "INSERT OR REPLACE INTO meta VALUES (?,?)",
        &[Value::Text(key.to_string()), Value::Text(value.to_string())],
    )?;
    Ok(())
}

/// Identifies which source a cache SQLite index file belongs to.
fn classify_index(name: &str) -> Option<&'static str> {
    if !name.ends_with(".sqlite3") {
        return None;
    }
    if name.starts_with("claude-app-usage-v5-") {
        Some("claude")
    } else if name.starts_with("harness-v7-magpie-") {
        Some("magpie")
    } else if name.starts_with("harness-v6-codex-") {
        Some("codex")
    } else if name.starts_with("harness-v6-qoder-") {
        Some("qoder")
    } else if name.starts_with("harness-v4-workbuddy-") {
        Some("workbuddy")
    } else if name.starts_with("harness-v4-deepseek-harness-") {
        Some("deepseek-harness")
    } else if name.starts_with("harness-gemini-v5-") {
        Some("gemini")
    } else {
        None
    }
}

/// Canonical display label for each source id.
pub fn tool_name(source: &str) -> &'static str {
    match source {
        "magpie" => "Magpie",
        "opencodex" => "OpenCodex",
        "claude" => "Claude",
        "codex" => "ChatGPT",
        "gemini" => "Gemini",
        "cursor" => "Cursor",
        "opencode" => "OpenCode",
        "qoder" => "Qoder",
        "workbuddy" => "WorkBuddy",
        "deepseek-harness" => "DeepSeek",
        _ => "Other",
    }
}

fn opt_text(value: Option<&Json>) -> Value {
    match value.and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => Value::Text(text.to_string()),
        None => Value::Null,
    }
}

fn opt_real(value: Option<f64>) -> Value {
    match value.filter(|v| v.is_finite()) {
        Some(v) => Value::Real(v),
        None => Value::Null,
    }
}

fn opt_int(value: Option<i64>) -> Value {
    match value {
        Some(v) => Value::Integer(v),
        None => Value::Null,
    }
}

fn as_i64(value: Option<&Json>) -> i64 {
    value.and_then(Json::integer).or_else(|| value.and_then(Json::number).map(|n| n.round() as i64)).unwrap_or(0)
}

fn as_f64(value: Option<&Json>) -> Option<f64> {
    value.and_then(Json::number).or_else(|| value.and_then(Json::integer).map(|n| n as f64)).filter(|v| v.is_finite())
}

/// Syncs new requests from all local SQLite source indexes into `history-archive.sqlite3`, and periodically moves rows
/// older than 30 days into `archived_requests` (still fully queryable).
pub fn sync_and_archive(state_dir: &Path, cache_dir: &Path, now: f64, force: bool) -> Fallible<()> {
    let db = open_rw(state_dir)?;
    let prev_version = db
        .first("SELECT value FROM meta WHERE key='sync_version'", &[])
        .ok()
        .flatten()
        .and_then(|row| database::text(&row[0]).map(String::from));
    let needs_backfill = prev_version.as_deref() != Some(HISTORY_SYNC_VERSION);

    if !force
        && !needs_backfill
        && let Some(last) = meta_f64(&db, "last_sync_at")
        && now - last >= 0.0
        && now - last < SYNC_THROTTLE_SECS
    {
        return Ok(());
    }

    let cutoff = now - ARCHIVE_AGE_SECS;
    let mut index_files: Vec<(PathBuf, &'static str, String)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(source) = classify_index(&name) {
                index_files.push((entry.path(), source, name));
            }
        }
    }
    index_files.sort_by(|a, b| a.2.cmp(&b.2));

    transaction(&db, || {
        for (path, source, file_name) in &index_files {
            let wm_key = format!("wm:{file_name}");
            let watermark =
                if needs_backfill && *source == "claude" { 0.0 } else { meta_f64(&db, &wm_key).unwrap_or(0.0) };
            let since = (watermark - WATERMARK_OVERLAP_SECS).max(0.0);
            let max_ts = if *source == "claude" {
                sync_claude_index(&db, path, since, cutoff)?
            } else {
                sync_harness_index(&db, path, source, since, cutoff)?
            };
            if max_ts > watermark {
                set_meta(&db, &wm_key, &format!("{max_ts:.3}"))?;
            }
        }
        if needs_backfill {
            set_meta(&db, "sync_version", HISTORY_SYNC_VERSION)?;
        }
        set_meta(&db, "last_sync_at", &format!("{now:.3}"))?;

        let last_archive = meta_f64(&db, "last_archive_at").unwrap_or(0.0);
        if force || last_archive == 0.0 || now - last_archive >= ARCHIVE_INTERVAL_SECS {
            archive_in_tx(&db, now)?;
        }
        Ok(())
    })
}

/// Immediately runs the 30-day archive pass on `history-archive.sqlite3`.
pub fn archive_now(state_dir: &Path, now: f64) -> Fallible<u64> {
    let db = open_rw(state_dir)?;
    transaction(&db, || archive_in_tx(&db, now))
}

fn archive_in_tx(db: &Database, now: f64) -> Fallible<u64> {
    let cutoff = now - ARCHIVE_AGE_SECS;
    db.run("INSERT OR REPLACE INTO archived_requests SELECT * FROM requests WHERE ts < ?", &[Value::Real(cutoff)])?;
    let moved = db.changes();
    if moved > 0 {
        db.run("DELETE FROM requests WHERE ts < ?", &[Value::Real(cutoff)])?;
    }
    set_meta(db, "last_archive_at", &format!("{now:.3}"))?;
    Ok(moved)
}

fn upsert_row(db: &Database, cutoff: f64, ts: f64, params: &[Value]) -> Fallible<()> {
    let sql = if ts < cutoff { INSERT_ARCHIVE } else { INSERT_HOT };
    db.run(sql, params)?;
    Ok(())
}

fn sync_claude_index(dest: &Database, index_path: &Path, since: f64, cutoff: f64) -> Fallible<f64> {
    let Ok(src) = Database::open(index_path, 2.0, Mode::ReadOnly) else { return Ok(since) };
    let Ok(rows) = src.rows(
        "SELECT id, ts, model, i, o, w5, w1, r, cost, speed, geo, tier, project FROM canonical WHERE ts >= ? ORDER BY ts ASC",
        &[Value::Real(since)],
    ) else {
        return Ok(since);
    };
    let mut max_ts = since;
    for row in rows {
        let Some(row_id) = database::int(&row[0]) else { continue };
        let Some(ts) = database::double(&row[1]) else { continue };
        let model = database::text(&row[2]).unwrap_or("").to_string();
        if model.is_empty() {
            continue;
        }
        let input = database::int(&row[3]).unwrap_or(0).max(0);
        let output = database::int(&row[4]).unwrap_or(0).max(0);
        let w5 = database::int(&row[5]).unwrap_or(0).max(0);
        let w1 = database::int(&row[6]).unwrap_or(0).max(0);
        let writes = w5 + w1;
        let cached = database::int(&row[7]).unwrap_or(0).max(0);
        let speed = database::text(&row[9]).unwrap_or("standard");
        let geo = database::text(&row[10]).unwrap_or("global");
        let tier = database::text(&row[11]).unwrap_or("standard");
        let cost = database::double(&row[8]).or_else(|| {
            let metrics = [input as f64, output as f64, w5 as f64, w1 as f64, cached as f64];
            crate::pricing::claude::cost(&model, &metrics, speed, geo, tier)
        });
        let project = database::text(&row[12]).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let id = format!("claude:{row_id}");
        let params = [
            Value::Text(id),
            Value::Real(ts),
            Value::Text("claude".to_string()),
            Value::Text("Claude".to_string()),
            Value::Text(model),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Integer(input),
            Value::Integer(output),
            Value::Integer(cached),
            Value::Integer(writes),
            opt_real(cost),
            Value::Null,
            Value::Null,
            Value::Null,
            project.map_or(Value::Null, Value::Text),
        ];
        upsert_row(dest, cutoff, ts, &params)?;
        if ts > max_ts {
            max_ts = ts;
        }
    }
    Ok(max_ts)
}

fn sync_harness_index(dest: &Database, index_path: &Path, source: &str, since: f64, cutoff: f64) -> Fallible<f64> {
    let Ok(src) = Database::open(index_path, 2.0, Mode::ReadOnly) else { return Ok(since) };
    let Ok(rows) =
        src.rows("SELECT id, ts, data FROM events WHERE ts >= ? GROUP BY id ORDER BY ts ASC", &[Value::Real(since)])
    else {
        return Ok(since);
    };
    let mut max_ts = since;
    for row in rows {
        let Some(raw_id) = database::text(&row[0]) else { continue };
        let Some(ts) = database::double(&row[1]) else { continue };
        let Some(text) = database::text(&row[2]) else { continue };
        let Ok(Json::Object(event)) = Json::parse_str(text) else { continue };
        let model = event.get("model").and_then(Json::as_str).unwrap_or("").trim().to_string();
        if model.is_empty() {
            continue;
        }
        let input = as_i64(event.get("input")).max(0);
        let output = as_i64(event.get("output")).max(0);
        let cached = as_i64(event.get("cached")).max(0);
        let writes = as_i64(event.get("writes")).max(0);
        let cost = as_f64(event.get("cost")).or_else(|| harness::magpie_price(&event));
        let ms = as_f64(event.get("ms")).filter(|v| *v > 0.0);
        let ttft_ms = as_f64(event.get("ttftMs")).filter(|v| *v >= 0.0);
        let status = event.get("status").and_then(Json::integer).filter(|s| (100..600).contains(s));
        let agent = event
            .get("agent")
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| Some(tool_name(source).to_string()));
        let id = format!("{source}:{raw_id}");
        let params = [
            Value::Text(id),
            Value::Real(ts),
            Value::Text(source.to_string()),
            agent.map_or(Value::Null, Value::Text),
            Value::Text(model),
            opt_text(event.get("requestedModel")),
            opt_text(event.get("provider")),
            opt_text(event.get("account")),
            opt_text(event.get("protocol")),
            opt_text(event.get("auth")),
            Value::Integer(input),
            Value::Integer(output),
            Value::Integer(cached),
            Value::Integer(writes),
            opt_real(cost),
            opt_real(ms),
            opt_real(ttft_ms),
            opt_int(status),
            opt_text(event.get("project")),
        ];
        upsert_row(dest, cutoff, ts, &params)?;
        if ts > max_ts {
            max_ts = ts;
        }
    }
    Ok(max_ts)
}

fn compute_speed(output: i64, ms: Option<f64>, ttft_ms: Option<f64>) -> Option<f64> {
    if output <= 0 {
        return None;
    }
    let total_ms = ms.filter(|v| *v > 0.0)?;
    let decode_ms = match ttft_ms {
        Some(ttft) if ttft >= 0.0 && total_ms > ttft => {
            let diff = total_ms - ttft;
            if diff < 200.0 {
                return None;
            }
            diff
        }
        Some(ttft) if ttft >= total_ms => return None,
        _ => total_ms,
    };
    Some((output as f64) / (decode_ms / 1000.0))
}

fn compute_cache_rate(input: i64, cached: i64, writes: i64) -> Option<f64> {
    let total_prompt = input + cached + writes;
    if total_prompt <= 0 {
        return None;
    }
    Some(((cached as f64) / (total_prompt as f64)) * 100.0)
}

/// Queries per-request history across hot (`requests`) and/or archived (`archived_requests`) tables, read-only.
pub fn query(state_dir: &Path, request: &HistoryQuery) -> Object {
    let q = request.normalized();
    let Some(db) = open_ro(state_dir) else {
        return empty_result();
    };

    let hot_count = count_table(&db, "requests");
    let archived_count = count_table(&db, "archived_requests");
    let last_archived = meta_f64(&db, "last_archive_at");
    let sources = available_sources(&db);

    let from_sql = match q.scope.as_str() {
        "recent" => "SELECT *, 0 AS is_archived FROM requests".to_string(),
        "archived" => "SELECT *, 1 AS is_archived FROM archived_requests".to_string(),
        _ => "SELECT *, 0 AS is_archived FROM requests UNION ALL SELECT *, 1 AS is_archived FROM archived_requests"
            .to_string(),
    };

    let mut clauses: Vec<&str> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    if let Some(source) = &q.source {
        clauses.push("source = ?");
        args.push(Value::Text(source.clone()));
    }
    if let Some(since) = q.since {
        clauses.push("ts >= ?");
        args.push(Value::Real(since));
    }
    if let Some(until) = q.until {
        clauses.push("ts <= ?");
        args.push(Value::Real(until));
    }
    if let Some(term) = &q.q {
        let pattern = format!("%{}%", term.to_lowercase());
        clauses.push(
            "(LOWER(model) LIKE ? OR LOWER(COALESCE(requested_model,'')) LIKE ? OR LOWER(COALESCE(provider,'')) LIKE ? OR LOWER(COALESCE(account,'')) LIKE ? OR LOWER(COALESCE(agent,'')) LIKE ? OR LOWER(COALESCE(project,'')) LIKE ? OR LOWER(source) LIKE ?)",
        );
        for _ in 0..7 {
            args.push(Value::Text(pattern.clone()));
        }
    }
    let where_sql = if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) };

    let count_sql = format!("SELECT COUNT(*) FROM ({from_sql}) AS combined{where_sql}");
    let total =
        db.first(&count_sql, &args).ok().flatten().and_then(|row| database::int(&row[0])).unwrap_or(0).max(0) as usize;

    let mut page_clauses = clauses;
    let mut page_args = args;
    let use_cursor = q.before_ts.is_some();
    if let Some(before_ts) = q.before_ts {
        if let Some(before_id) = &q.before_id {
            page_clauses.push("(ts < ? OR (ts = ? AND id < ?))");
            page_args.push(Value::Real(before_ts));
            page_args.push(Value::Real(before_ts));
            page_args.push(Value::Text(before_id.clone()));
        } else {
            page_clauses.push("ts < ?");
            page_args.push(Value::Real(before_ts));
        }
    }
    let page_where =
        if page_clauses.is_empty() { String::new() } else { format!(" WHERE {}", page_clauses.join(" AND ")) };
    let fetch_limit = q.limit + 1;
    let select_sql = if use_cursor {
        page_args.push(Value::Integer(fetch_limit as i64));
        format!(
            "SELECT id, ts, source, agent, model, requested_model, provider, account, protocol, auth, input, output, cached, writes, cost, ms, ttft_ms, status, project, is_archived FROM ({from_sql}) AS combined{page_where} ORDER BY ts DESC, id DESC LIMIT ?"
        )
    } else {
        page_args.push(Value::Integer(fetch_limit as i64));
        page_args.push(Value::Integer(q.offset as i64));
        format!(
            "SELECT id, ts, source, agent, model, requested_model, provider, account, protocol, auth, input, output, cached, writes, cost, ms, ttft_ms, status, project, is_archived FROM ({from_sql}) AS combined{page_where} ORDER BY ts DESC, id DESC LIMIT ? OFFSET ?"
        )
    };

    let mut rows = db.rows(&select_sql, &page_args).unwrap_or_default();
    let has_more = rows.len() > q.limit;
    if has_more {
        rows.truncate(q.limit);
    }
    let mut items: Vec<Json> = Vec::with_capacity(rows.len());
    for row in rows {
        let id = database::text(&row[0]).unwrap_or("").to_string();
        let ts = database::double(&row[1]).unwrap_or(0.0);
        let source = database::text(&row[2]).unwrap_or("").to_string();
        let agent = database::text(&row[3]).map(String::from);
        let model = database::text(&row[4]).unwrap_or("").to_string();
        let requested_model = database::text(&row[5]).map(String::from);
        let provider = database::text(&row[6]).map(String::from);
        let account = database::text(&row[7]).map(String::from);
        let protocol = database::text(&row[8]).map(String::from);
        let auth = database::text(&row[9]).map(String::from);
        let fresh_input = database::int(&row[10]).unwrap_or(0);
        let output = database::int(&row[11]).unwrap_or(0);
        let cached = database::int(&row[12]).unwrap_or(0);
        let writes = database::int(&row[13]).unwrap_or(0);
        let cost = database::double(&row[14]).or_else(|| {
            if source == "claude" {
                let metrics = [fresh_input as f64, output as f64, writes as f64, 0.0, cached as f64];
                crate::pricing::claude::cost(&model, &metrics, "standard", "global", "standard")
            } else {
                None
            }
        });
        let ms = database::double(&row[15]);
        let ttft_ms = database::double(&row[16]);
        let status = database::int(&row[17]);
        let project = database::text(&row[18]).map(String::from);
        let archived = database::int(&row[19]).unwrap_or(0) != 0;

        let total_input = fresh_input + cached + writes;
        let cache_rate = compute_cache_rate(fresh_input, cached, writes);
        let speed = compute_speed(output, ms, ttft_ms);

        let mut item = object! {
            "id" => id,
            "ts" => ts,
            "source" => source.as_str(),
            "toolName" => tool_name(&source),
            "model" => model,
            "input" => total_input,
            "freshInput" => fresh_input,
            "output" => output,
            "cached" => cached,
            "writes" => writes,
            "archived" => archived,
        };
        if let Some(v) = agent {
            item.insert("agent", v);
        }
        if let Some(v) = requested_model {
            item.insert("requestedModel", v);
        }
        if let Some(v) = provider {
            item.insert("provider", v);
        }
        if let Some(v) = account {
            item.insert("account", v);
        }
        if let Some(v) = protocol {
            item.insert("protocol", v);
        }
        if let Some(v) = auth {
            item.insert("auth", v);
        }
        if let Some(v) = cache_rate {
            item.insert("cacheRate", (v * 100.0).round() / 100.0);
        }
        if let Some(v) = cost {
            item.insert("cost", v);
        }
        if let Some(v) = ms {
            item.insert("ms", v);
        }
        if let Some(v) = ttft_ms {
            item.insert("ttftMs", v);
        }
        if let Some(v) = speed {
            item.insert("speed", (v * 10.0).round() / 10.0);
        }
        if let Some(v) = status {
            item.insert("status", v);
        }
        if let Some(v) = project {
            item.insert("project", v);
        }
        items.push(Json::Object(item));
    }

    let mut out = object! {
        "items" => Json::Array(items),
        "total" => total as i64,
        "hotCount" => hot_count as i64,
        "archivedCount" => archived_count as i64,
        "hasMore" => has_more,
        "sources" => Json::Array(sources),
    };
    if let Some(at) = last_archived {
        out.insert("lastArchivedAt", at);
    }
    out
}

fn empty_result() -> Object {
    object! {
        "items" => Json::Array(vec![]),
        "total" => 0,
        "hotCount" => 0,
        "archivedCount" => 0,
        "hasMore" => false,
        "sources" => Json::Array(vec![]),
    }
}

fn count_table(db: &Database, table: &str) -> usize {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    db.first(&sql, &[]).ok().flatten().and_then(|row| database::int(&row[0])).unwrap_or(0).max(0) as usize
}

fn available_sources(db: &Database) -> Vec<Json> {
    let mut counts: HashMap<String, i64> = HashMap::new();
    for table in ["requests", "archived_requests"] {
        let sql = format!("SELECT source, COUNT(*) FROM {table} GROUP BY source");
        if let Ok(rows) = db.rows(&sql, &[]) {
            for row in rows {
                if let (Some(src), Some(n)) = (database::text(&row[0]), database::int(&row[1])) {
                    *counts.entry(src.to_string()).or_insert(0) += n;
                }
            }
        }
    }
    let mut pairs: Vec<(String, i64)> = counts.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs
        .into_iter()
        .map(|(id, count)| {
            let name = tool_name(&id);
            Json::Object(object! { "id" => id, "name" => name, "count" => count })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness;
    use jiff::tz::TimeZone;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("starmeter-history-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn syncs_magpie_metadata_archives_old_rows_and_queries_both() {
        let root = temp_dir("magpie");
        let state = root.join("state");
        let cache = root.join("cache");
        let magpie_dir = root.join("magpie");
        std::fs::create_dir_all(&magpie_dir).unwrap();

        let now = 1_760_000_000.0;
        let old_ts = now - 40.0 * 86_400.0;
        let recent_ts = now - 60.0;

        let line = |ts: f64, model: &str, served: &str, out: i64, ms: i64, ttft: i64, status: i64| {
            format!(
                r#"{{"t":{ts},"agent":"Claude Desktop","provider":"Google Gemini","account":"generative","protocol":"Anthropic -> Chat","auth":"API","model":"{model}","served":"{served}","in":2600,"out":{out},"cache_read":407000,"cache_write":0,"cost":0.048,"ms":{ms},"ttft_ms":{ttft},"status":{status}}}"#
            )
        };
        std::fs::write(
            magpie_dir.join("usage.jsonl"),
            format!(
                "{}\n{}\n",
                line(old_ts, "google/gemini-4-carbon", "gemini-4-carbon", 200, 17000, 8000, 200),
                line(recent_ts, "google/gemini-4-carbon", "gemini-4-carbon", 544, 17000, 8400, 200),
            ),
        )
        .unwrap();

        let _ = harness::jsonl_usage(
            "magpie",
            &magpie_dir.to_string_lossy(),
            &cache,
            0.0,
            now + 10.0,
            &TimeZone::UTC,
            false,
            None,
            Some(&harness::magpie_price),
            None,
        )
        .unwrap();

        sync_and_archive(&state, &cache, now, true).unwrap();

        // Query all (hot + archived): both records returned, newest first.
        let all = query(&state, &HistoryQuery::default());
        assert_eq!(all.get("total").and_then(Json::integer), Some(2));
        assert_eq!(all.get("hotCount").and_then(Json::integer), Some(1));
        assert_eq!(all.get("archivedCount").and_then(Json::integer), Some(1));
        let items = all.get("items").and_then(Json::as_array).unwrap();
        let newest = items[0].as_object().unwrap();
        assert_eq!(newest.get("requestedModel").and_then(Json::as_str), Some("google/gemini-4-carbon"));
        assert_eq!(newest.get("model").and_then(Json::as_str), Some("gemini-4-carbon"));
        assert_eq!(newest.get("provider").and_then(Json::as_str), Some("Google Gemini"));
        assert_eq!(newest.get("account").and_then(Json::as_str), Some("generative"));
        assert_eq!(newest.get("protocol").and_then(Json::as_str), Some("Anthropic -> Chat"));
        assert_eq!(newest.get("auth").and_then(Json::as_str), Some("API"));
        assert_eq!(newest.get("status").and_then(Json::integer), Some(200));
        assert_eq!(newest.get("ms").and_then(Json::number), Some(17000.0));
        assert_eq!(newest.get("ttftMs").and_then(Json::number), Some(8400.0));
        // Speed = 544 / ((17000 - 8400)/1000) = 63.3 tokens/s
        let speed = newest.get("speed").and_then(Json::number).unwrap();
        assert!((speed - 63.3).abs() < 0.2, "unexpected speed {speed}");
        assert_eq!(newest.get("archived").and_then(Json::as_bool), Some(false));
        assert_eq!(items[1].as_object().unwrap().get("archived").and_then(Json::as_bool), Some(true));

        // Scope filter: archived only & keyword search.
        let archived_only =
            query(&state, &HistoryQuery { scope: "archived".into(), q: Some("carbon".into()), ..Default::default() });
        assert_eq!(archived_only.get("total").and_then(Json::integer), Some(1));

        // Periodic archive moves hot row to archive when time advances past 30 days.
        let moved = archive_now(&state, now + 35.0 * 86_400.0).unwrap();
        assert_eq!(moved, 1);
        let after = query(&state, &HistoryQuery::default());
        assert_eq!(after.get("hotCount").and_then(Json::integer), Some(0));
        assert_eq!(after.get("archivedCount").and_then(Json::integer), Some(2));
        assert_eq!(after.get("total").and_then(Json::integer), Some(2));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn computes_claude_api_cost_when_canonical_cost_is_null() {
        let root = temp_dir("claude-cost");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let claude_db_path = cache.join("claude-app-usage-v5-abcdef123456.sqlite3");
        let cdb = Database::open(&claude_db_path, 5.0, Mode::ReadWrite).unwrap();
        cdb.execute(
            "CREATE TABLE canonical(id INTEGER PRIMARY KEY,ts REAL,model TEXT,i INTEGER,o INTEGER,w5 INTEGER,w1 INTEGER,r INTEGER,cost REAL,speed TEXT,geo TEXT,tier TEXT,session BLOB,project TEXT);",
        )
        .unwrap();
        let now = 1_760_000_000.0;
        cdb.run(
            "INSERT INTO canonical VALUES (1,?,'claude-sonnet-4-5-20250929',10000,2000,5000,0,100000,NULL,'standard','global','standard',X'01','starmeter')",
            &[Value::Real(now - 30.0)],
        )
        .unwrap();
        drop(cdb);

        sync_and_archive(&state, &cache, now, true).unwrap();
        let page = query(&state, &HistoryQuery { source: Some("claude".into()), ..Default::default() });
        assert_eq!(page.get("total").and_then(Json::integer), Some(1));
        let item = page.get("items").and_then(Json::as_array).unwrap()[0].as_object().unwrap();
        let cost = item.get("cost").and_then(Json::number).expect("claude cost should be estimated");
        assert!(cost > 0.01, "expected positive Claude API cost, got {cost}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cursor_pagination_handles_concurrent_inserts_without_duplicates() {
        let root = temp_dir("cursor-page");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let db = open_rw(&state).unwrap();
        let now = 1_760_000_000.0;
        for i in 1..=4 {
            db.run(
                "INSERT INTO requests(id,ts,source,agent,model,input,output,cached,writes) VALUES (?,?,?,?,?,?,?,?,?)",
                &[
                    Value::Text(format!("r{i}")),
                    Value::Real(now - (5 - i) as f64 * 10.0),
                    Value::Text("claude".into()),
                    Value::Text("Claude".into()),
                    Value::Text("claude-sonnet-4-5".into()),
                    Value::Integer(100),
                    Value::Integer(20),
                    Value::Integer(0),
                    Value::Integer(0),
                ],
            )
            .unwrap();
        }
        drop(db);

        // Load page 1 (newest 2 rows: r4, r3).
        let page1 = query(&state, &HistoryQuery { limit: 2, ..Default::default() });
        let items1 = page1.get("items").and_then(Json::as_array).unwrap();
        let ids1: Vec<&str> =
            items1.iter().map(|v| v.as_object().unwrap().get("id").and_then(Json::as_str).unwrap()).collect();
        assert_eq!(ids1, vec!["r4", "r3"]);
        assert_eq!(page1.get("hasMore").and_then(Json::as_bool), Some(true));

        let last = items1.last().unwrap().as_object().unwrap();
        let cursor_ts = last.get("ts").and_then(Json::number).unwrap();
        let cursor_id = last.get("id").and_then(Json::as_str).unwrap().to_string();

        // Two brand-new requests arrive concurrently before the user clicks "加载更多".
        let db = open_rw(&state).unwrap();
        for i in 5..=6 {
            db.run(
                "INSERT INTO requests(id,ts,source,agent,model,input,output,cached,writes) VALUES (?,?,?,?,?,?,?,?,?)",
                &[
                    Value::Text(format!("r{i}")),
                    Value::Real(now + i as f64),
                    Value::Text("claude".into()),
                    Value::Text("Claude".into()),
                    Value::Text("claude-sonnet-4-5".into()),
                    Value::Integer(100),
                    Value::Integer(20),
                    Value::Integer(0),
                    Value::Integer(0),
                ],
            )
            .unwrap();
        }
        drop(db);

        // Page 2 with keyset cursor must return strictly older rows (r2, r1) with zero overlap with r4/r3.
        let page2 = query(
            &state,
            &HistoryQuery { limit: 2, before_ts: Some(cursor_ts), before_id: Some(cursor_id), ..Default::default() },
        );
        let items2 = page2.get("items").and_then(Json::as_array).unwrap();
        let ids2: Vec<&str> =
            items2.iter().map(|v| v.as_object().unwrap().get("id").and_then(Json::as_str).unwrap()).collect();
        assert_eq!(ids2, vec!["r2", "r1"]);
        assert_eq!(page2.get("hasMore").and_then(Json::as_bool), Some(false));

        let _ = std::fs::remove_dir_all(&root);
    }
}
