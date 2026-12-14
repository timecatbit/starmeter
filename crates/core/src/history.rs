//! Permanent per-request history index with periodic archiving: collects normalized non-PII request records from each
//! source's local SQLite index into `<state_dir>/history-archive.sqlite3`, moves rows older than 30 days into
//! `archived_requests` once every 24 hours, and keeps every hot and archived record queryable across tool, keyword,
//! date, and archive filters.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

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
/// Window used to match gateway-proxied requests against local client logs (matches `tally::MATCH_WINDOW`).
const GATEWAY_MATCH_WINDOW_SECS: f64 = 120.0;
/// Bumped when enrichment or key schema changes:
/// - v2: compute Claude API cost estimates when canonical.cost is NULL
/// - v3: stable request-derived keys (HIST-1), cross-table dedup cleanup (HIST-2), gateway dedup column (HIST-4)
/// - v4: unified `claude:k:` key migration & dedup (HIST-8), drop redundant prefix indexes + VACUUM (HIST-10)
const HISTORY_SYNC_VERSION: &str = "4";
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

/// In-memory sync throttle keyed by `(state_dir, cache_dir)` so frequent 1–5s live ticks skip opening the RW DB or
/// running DDL when within `SYNC_THROTTLE_SECS` (`HIST-6`).
static LAST_SYNC: OnceLock<Mutex<HashMap<(PathBuf, PathBuf), f64>>> = OnceLock::new();

fn last_sync_map() -> &'static Mutex<HashMap<(PathBuf, PathBuf), f64>> {
    LAST_SYNC.get_or_init(|| Mutex::new(HashMap::new()))
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS request_efforts(id TEXT PRIMARY KEY, effort TEXT NOT NULL);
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
    project TEXT,
    via_gateway INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS requests_ts_id ON requests(ts DESC, id DESC);
CREATE INDEX IF NOT EXISTS requests_source_ts_id ON requests(source, ts DESC, id DESC);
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
    project TEXT,
    via_gateway INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS archived_requests_ts_id ON archived_requests(ts DESC, id DESC);
CREATE INDEX IF NOT EXISTS archived_requests_source_ts_id ON archived_requests(source, ts DESC, id DESC);
";

const INSERT_HOT: &str = "INSERT OR REPLACE INTO requests VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";
const INSERT_ARCHIVE: &str =
    "INSERT OR REPLACE INTO archived_requests VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)";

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

fn ensure_column(db: &Database, table: &str, col: &str, ddl: &str) -> Fallible<()> {
    let cols = db.rows(&format!("PRAGMA table_info({table})"), &[])?;
    if !cols.iter().any(|row| database::text(&row[1]) == Some(col)) {
        db.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {ddl}"))?;
    }
    Ok(())
}

fn open_rw(state_dir: &Path) -> Fallible<Database> {
    files::make_directory(state_dir, 0o700)?;
    let path = db_path(state_dir);
    let db = Database::open(&path, 10.0, Mode::ReadWrite)?;
    files::owner_only(&path);
    let _ = db.execute("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;");
    db.execute(SCHEMA)?;
    ensure_column(&db, "requests", "via_gateway", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&db, "archived_requests", "via_gateway", "INTEGER NOT NULL DEFAULT 0")?;
    // Keep the common case (no gateway) cheap even for large archives. Old schemas need
    // the column migration above before these small, duplicate-only indexes can be built.
    db.execute(
        "CREATE INDEX IF NOT EXISTS requests_hidden ON requests(via_gateway) WHERE via_gateway != 0;
         CREATE INDEX IF NOT EXISTS archived_requests_hidden ON archived_requests(via_gateway) WHERE via_gateway != 0;",
    )?;
    Ok(db)
}

fn open_ro(state_dir: &Path) -> Option<Database> {
    let path = db_path(state_dir);
    if !path.is_file() {
        return None;
    }
    Database::open(&path, 5.0, Mode::ReadOnly).ok()
}

fn table_has_column(db: &Database, table: &str, col: &str) -> bool {
    db.rows(&format!("PRAGMA table_info({table})"), &[])
        .ok()
        .is_some_and(|cols| cols.iter().any(|row| database::text(&row[1]) == Some(col)))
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

/// Identifies which source a cache SQLite index file belongs to using `harness::index_version` so index version bumps
/// never silently break history sync (`HIST-10`).
fn classify_index(name: &str) -> Option<&'static str> {
    if !name.ends_with(".sqlite3") {
        return None;
    }
    if name.starts_with("claude-app-usage-v6-") {
        return Some("claude");
    }
    if name.starts_with(harness::GEMINI_INDEX_PREFIX) {
        return Some("gemini");
    }
    for source in ["magpie", "codex", "qoder", "workbuddy", "deepseek-harness"] {
        let prefix = format!("harness-v{}-{source}-", harness::index_version(source));
        if name.starts_with(&prefix) {
            return Some(source);
        }
    }
    None
}

/// Canonical display label for each source id.
pub fn tool_name(source: &str) -> &'static str {
    match source {
        "magpie" => "Magpie",
        "opencodex" => "OpenCodex",
        "claude" => "Claude",
        "codex" => "ChatGPT",
        "gemini" => "Gemini",
        "cursor" => "Grok Build",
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

fn cache_scope_hash(cache_dir: &Path) -> String {
    let raw = cache_dir.to_string_lossy();
    let d = crate::claude_usage::digest(vec![Json::from(raw.as_ref())]);
    crate::claude_usage::hex(&d[..6])
}

#[allow(clippy::too_many_arguments)]
fn stable_claude_id(
    stable_key: Option<&[u8]>,
    session: Option<&[u8]>,
    ts: f64,
    model: &str,
    input: i64,
    output: i64,
    w5: i64,
    w1: i64,
    cached: i64,
) -> String {
    if let Some(key) = stable_key.filter(|k| !k.is_empty()) {
        return format!("claude:k:{}", crate::claude_usage::hex(key));
    }
    let session_hex = session.map(crate::claude_usage::hex).unwrap_or_default();
    let digest = crate::claude_usage::digest(vec![
        "claude-content".into(),
        session_hex.into(),
        Json::Int((ts * 1000.0).round() as i64),
        model.into(),
        Json::Int(input),
        Json::Int(output),
        Json::Int(w5),
        Json::Int(w1),
        Json::Int(cached),
    ]);
    format!("claude:c:{}", crate::claude_usage::hex(&digest))
}

#[allow(clippy::too_many_arguments)]
fn stable_magpie_id(
    ts: f64,
    agent: Option<&str>,
    model: &str,
    requested_model: Option<&str>,
    provider: Option<&str>,
    account: Option<&str>,
    input: i64,
    output: i64,
    cached: i64,
    writes: i64,
    ms: Option<f64>,
    ttft_ms: Option<f64>,
    status: Option<i64>,
    occ: usize,
) -> String {
    let digest = crate::claude_usage::digest(vec![
        "magpie-content".into(),
        Json::Int((ts * 1000.0).round() as i64),
        agent.unwrap_or("").into(),
        model.into(),
        requested_model.unwrap_or("").into(),
        provider.unwrap_or("").into(),
        account.unwrap_or("").into(),
        Json::Int(input),
        Json::Int(output),
        Json::Int(cached),
        Json::Int(writes),
        Json::Int(ms.map(|v| v.round() as i64).unwrap_or(-1)),
        Json::Int(ttft_ms.map(|v| v.round() as i64).unwrap_or(-1)),
        Json::Int(status.unwrap_or(-1)),
        Json::Int(occ as i64),
    ]);
    format!("magpie:{}", crate::claude_usage::hex(&digest))
}

/// Whether the history has still to be filled from the start (a new sync version, or none yet): seconds of reading
/// every index, which the background refresh does rather than a pinned panel's live tick (UX-33). Once filled it stays
/// filled for the process, so the live tick doesn't open the database to ask again.
pub fn needs_backfill(state_dir: &Path) -> bool {
    static FILLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if FILLED.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let path = db_path(state_dir);
    let filled = path.is_file()
        && Database::open(&path, 1.0, Mode::ReadOnly)
            .ok()
            .and_then(|db| db.first("SELECT value FROM meta WHERE key='sync_version'", &[]).ok().flatten())
            .and_then(|row| database::text(&row[0]).map(String::from))
            .as_deref()
            == Some(HISTORY_SYNC_VERSION);
    if filled {
        FILLED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    !filled
}

/// Syncs new requests from all local SQLite source indexes into `history-archive.sqlite3`, and periodically moves rows
/// older than 30 days into `archived_requests` (still fully queryable).
pub fn sync_and_archive(state_dir: &Path, cache_dir: &Path, now: f64, force: bool) -> Fallible<()> {
    let throttle_key = (state_dir.to_path_buf(), cache_dir.to_path_buf());
    // Check in-memory throttle BEFORE opening the RW DB or running DDL (`HIST-6`).
    if !force && db_path(state_dir).is_file() {
        let map = last_sync_map().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&prev) = map.get(&throttle_key)
            && now - prev >= 0.0
            && now - prev < SYNC_THROTTLE_SECS
        {
            return Ok(());
        }
    }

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
        last_sync_map().lock().unwrap_or_else(|e| e.into_inner()).insert(throttle_key, last);
        return Ok(());
    }

    let cutoff = now - ARCHIVE_AGE_SECS;
    let mut index_files: Vec<(PathBuf, &'static str, String)> = Vec::new();
    let mut gateway_files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(source) = classify_index(&name) {
                index_files.push((entry.path(), source, name));
            } else if name.starts_with("harness-gateway-v2-") && name.ends_with(".sqlite3") {
                gateway_files.push(entry.path());
            }
        }
    }
    index_files.sort_by(|a, b| a.2.cmp(&b.2));
    gateway_files.sort();
    let cache_tag = cache_scope_hash(cache_dir);
    let has_magpie_index = index_files.iter().any(|(_, src, _)| *src == "magpie");

    let mut wrote_any = false;
    let mut retired_legacy: u64 = 0;
    let mut min_touched_ts = f64::INFINITY;
    let mut max_touched_ts = 0.0_f64;

    transaction(&db, || {
        // One-time v4 cleanup: cross-table dedup (`HIST-2`) + drop redundant prefix indexes (`HIST-10`).
        if needs_backfill {
            db.run(
                "DELETE FROM requests WHERE id IN (SELECT id FROM archived_requests) AND ts < ?",
                &[Value::Real(cutoff)],
            )?;
            db.run(
                "DELETE FROM archived_requests WHERE id IN (SELECT id FROM requests) AND ts >= ?",
                &[Value::Real(cutoff)],
            )?;
            db.run("DELETE FROM requests WHERE id IN (SELECT id FROM archived_requests)", &[])?;
            for idx in ["requests_ts", "requests_source_ts", "archived_requests_ts", "archived_requests_source_ts"] {
                let _ = db.execute(&format!("DROP INDEX IF EXISTS {idx}"));
            }
            wrote_any = true;
        }

        let mut ran_claude_key_upgrade = false;
        for (path, source, file_name) in &index_files {
            // Cache-scoped watermark so standalone & SwiftBar caches never overwrite each other (`HIST-1`).
            // Gemini v1 stored both clients under the agent "Gemini". Revisit old requests once per index.
            let projection = if *source == "gemini" { ":agent-v2" } else { "" };
            let wm_key = format!("wm:{cache_tag}:{file_name}{projection}");
            let upgraded_key = format!("claude-k-ready:{cache_tag}:{file_name}");
            let mut need_claude_key_upgrade = false;
            if *source == "claude" {
                let already_upgraded = db
                    .first("SELECT value FROM meta WHERE key=?", &[Value::Text(upgraded_key.clone())])
                    .ok()
                    .flatten()
                    .and_then(|r| database::text(&r[0]).map(|s| s == "1"))
                    .unwrap_or(false);
                if !already_upgraded && claude_index_has_complete_keys(path) {
                    need_claude_key_upgrade = true;
                }
            }
            let watermark =
                if (needs_backfill && (*source == "claude" || *source == "magpie")) || need_claude_key_upgrade {
                    0.0
                } else {
                    meta_f64(&db, &wm_key).unwrap_or(0.0)
                };
            let since = (watermark - WATERMARK_OVERLAP_SECS).max(0.0);
            let (max_ts, changed) = if *source == "claude" {
                sync_claude_index(&db, path, since, cutoff)?
            } else {
                sync_harness_index(&db, path, source, since, cutoff)?
            };
            if need_claude_key_upgrade {
                set_meta(&db, &upgraded_key, "1")?;
                ran_claude_key_upgrade = true;
                wrote_any = true;
            }
            if changed > 0 {
                wrote_any = true;
                min_touched_ts = min_touched_ts.min(since);
                max_touched_ts = max_touched_ts.max(max_ts);
            }
            // Full microsecond precision + tolerance so rounding never causes spurious idle writes (`HIST-9`).
            if max_ts > watermark + 1e-6 {
                set_meta(&db, &wm_key, &format!("{max_ts:.6}"))?;
                wrote_any = true;
            }
        }

        // Retire legacy sequential / content-hash keys ONLY on schema backfill, one-time Claude key upgrade, or
        // first run before the one-time retirement marker is recorded (`HIST-1`, `HIST-8`, `HIST-11`).
        let legacy_retired_flag = db
            .first("SELECT value FROM meta WHERE key='legacy_keys_retired_v1'", &[])
            .ok()
            .flatten()
            .and_then(|r| database::text(&r[0]).map(|s| s == "1"))
            .unwrap_or(false);
        if needs_backfill || ran_claude_key_upgrade || !legacy_retired_flag {
            retired_legacy = retire_legacy_keys(&db)?;
            if retired_legacy > 0 {
                wrote_any = true;
            }
            if !legacy_retired_flag {
                set_meta(&db, "legacy_keys_retired_v1", "1")?;
                wrote_any = true;
            }
        }

        // Mark gateway-proxied client rows so "全部来源" doesn't double-count (`HIST-4`).
        if (needs_backfill || (wrote_any && max_touched_ts > 0.0))
            && (has_magpie_index
                || db.first("SELECT 1 FROM requests WHERE source='magpie' LIMIT 1", &[])?.is_some()
                || db.first("SELECT 1 FROM archived_requests WHERE source='magpie' LIMIT 1", &[])?.is_some())
        {
            let (win_start, win_end) = if needs_backfill {
                (0.0, now + GATEWAY_MATCH_WINDOW_SECS)
            } else {
                ((min_touched_ts - GATEWAY_MATCH_WINDOW_SECS).max(0.0), max_touched_ts + GATEWAY_MATCH_WINDOW_SECS)
            };
            if mark_gateway_duplicates(&db, &gateway_files, win_start, win_end)? > 0 {
                wrote_any = true;
            }
        }

        let last_archive = meta_f64(&db, "last_archive_at").unwrap_or(0.0);
        let need_archive = force || last_archive == 0.0 || now - last_archive >= ARCHIVE_INTERVAL_SECS;
        if need_archive {
            archive_in_tx(&db, now)?;
            wrote_any = true;
        }

        if needs_backfill {
            set_meta(&db, "sync_version", HISTORY_SYNC_VERSION)?;
            wrote_any = true;
        }
        // Only write `last_sync_at` to SQLite when something actually changed (`HIST-6`, `HIST-9`).
        if wrote_any {
            set_meta(&db, "last_sync_at", &format!("{now:.6}"))?;
        }
        Ok(())
    })?;

    // Reclaim dropped index & migration free pages once after a schema version bump or bulk key retirement (`HIST-10`, `HIST-11`).
    if needs_backfill || retired_legacy > 0 {
        let _ = db.execute("VACUUM");
    }

    last_sync_map().lock().unwrap_or_else(|e| e.into_inner()).insert(throttle_key, now);
    Ok(())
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

/// Inserts into the table corresponding to `ts < cutoff` and removes any stale copy with the same `id` from the other
/// table (`HIST-2`). Returns true when the row was newly inserted or modified.
fn upsert_row(db: &Database, cutoff: f64, ts: f64, id: &str, params: &[Value], effort: Option<&str>) -> Fallible<bool> {
    let (target_table, other_table, sql) = if ts < cutoff {
        ("archived_requests", "requests", INSERT_ARCHIVE)
    } else {
        ("requests", "archived_requests", INSERT_HOT)
    };
    let id_val = Value::Text(id.to_string());
    // Keyed independently of storage temperature: the same request can move to the archive.
    let effort_changed = if let Some(effort) = effort {
        db.run("INSERT INTO request_efforts(id,effort) VALUES (?,?) ON CONFLICT(id) DO UPDATE SET effort=excluded.effort WHERE effort<>excluded.effort",
               &[id_val.clone(), Value::Text(effort.into())])?;
        db.changes() > 0
    } else {
        false
    };
    // Fast-path check: skip no-op rewrites inside the 120s overlap window so idle ticks don't dirty WAL (`HIST-6`).
    let existing = db
        .first(
            &format!(
                "SELECT ts, model, input, output, cached, writes, cost, ms, ttft_ms, status, project, agent FROM {target_table} WHERE id = ?"
            ),
            std::slice::from_ref(&id_val),
        )
        .ok()
        .flatten();
    let other_exists = db
        .first(&format!("SELECT 1 FROM {other_table} WHERE id = ?"), std::slice::from_ref(&id_val))
        .ok()
        .flatten()
        .is_some();
    let existing_project = existing.as_ref().and_then(|row| database::text(&row[10]).map(String::from));
    if let Some(row) = existing
        && !other_exists
        && row_matches_params(&row, params)
    {
        return Ok(effort_changed);
    }
    if other_exists {
        db.run(&format!("DELETE FROM {other_table} WHERE id = ?"), std::slice::from_ref(&id_val))?;
    }
    // Preserve gateway-enriched project when source record carries NULL project (`HIST-9`).
    if matches!(params[18], Value::Null)
        && let Some(proj) = existing_project
    {
        let mut preserved = params.to_vec();
        preserved[18] = Value::Text(proj);
        db.run(sql, &preserved)?;
    } else {
        db.run(sql, params)?;
    }
    Ok(true)
}

fn row_matches_params(row: &[Value], params: &[Value]) -> bool {
    let same_opt_f64 = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => (x - y).abs() < 1e-9,
        _ => false,
    };
    let p_f64 = |i: usize| database::double(&params[i]);
    let p_i64 = |i: usize| database::int(&params[i]);
    let p_str = |i: usize| database::text(&params[i]);
    // If incoming source row has no project (`None`), keep any gateway-enriched project on the existing row (`HIST-9`).
    let project_matches = match p_str(18) {
        None => true,
        incoming => database::text(&row[10]) == incoming,
    };
    same_opt_f64(database::double(&row[0]), p_f64(1))
        && database::text(&row[1]) == p_str(4)
        && database::int(&row[2]) == p_i64(10)
        && database::int(&row[3]) == p_i64(11)
        && database::int(&row[4]) == p_i64(12)
        && database::int(&row[5]) == p_i64(13)
        && same_opt_f64(database::double(&row[6]), p_f64(14))
        && same_opt_f64(database::double(&row[7]), p_f64(15))
        && same_opt_f64(database::double(&row[8]), p_f64(16))
        && database::int(&row[9]) == p_i64(17)
        && database::text(&row[11]) == p_str(3)
        && project_matches
}

fn retire_legacy_keys(db: &Database) -> Fallible<u64> {
    // Fast exit when no legacy Claude or Magpie rows exist in either table (`HIST-11`).
    let has_legacy = db
        .first(
            "SELECT 1 FROM requests
             WHERE (source = 'claude' AND id NOT LIKE 'claude:k:%')
                OR (source = 'magpie' AND LENGTH(id) < 35)
             UNION ALL
             SELECT 1 FROM archived_requests
             WHERE (source = 'claude' AND id NOT LIKE 'claude:k:%')
                OR (source = 'magpie' AND LENGTH(id) < 35)
             LIMIT 1",
            &[],
        )
        .ok()
        .flatten()
        .is_some();
    if !has_legacy {
        return Ok(0);
    }

    // Build an indexed temp table of unified keyed signatures in O(N) so deleting legacy rows is O(N log N)
    // instead of an O(N^2) correlated subquery (`HIST-1`, `HIST-8`, `HIST-11`), preserving ancient rows whose
    // transcripts are gone.
    db.execute(
        "CREATE TEMP TABLE IF NOT EXISTS _keyed_sigs (
            source TEXT NOT NULL,
            ts_ms INTEGER NOT NULL,
            model TEXT NOT NULL,
            input INTEGER NOT NULL,
            output INTEGER NOT NULL,
            cached INTEGER NOT NULL,
            writes INTEGER NOT NULL,
            PRIMARY KEY (source, ts_ms, model, input, output, cached, writes)
        ) WITHOUT ROWID;
        DELETE FROM _keyed_sigs;",
    )?;
    db.run(
        "INSERT OR IGNORE INTO _keyed_sigs (source, ts_ms, model, input, output, cached, writes)
         SELECT source, CAST(ROUND(ts * 1000.0) AS INTEGER), model, input, output, cached, writes
         FROM requests
         WHERE (source = 'claude' AND id LIKE 'claude:k:%') OR (source = 'magpie' AND LENGTH(id) >= 35)
         UNION ALL
         SELECT source, CAST(ROUND(ts * 1000.0) AS INTEGER), model, input, output, cached, writes
         FROM archived_requests
         WHERE (source = 'claude' AND id LIKE 'claude:k:%') OR (source = 'magpie' AND LENGTH(id) >= 35)",
        &[],
    )?;
    let has_keyed = db.first("SELECT 1 FROM _keyed_sigs LIMIT 1", &[]).ok().flatten().is_some();
    let mut retired = 0u64;
    if has_keyed {
        for table in ["requests", "archived_requests"] {
            db.run(
                &format!(
                    "DELETE FROM {table}
                     WHERE ((source = 'claude' AND id NOT LIKE 'claude:k:%')
                            OR (source = 'magpie' AND LENGTH(id) < 35))
                       AND EXISTS (
                           SELECT 1 FROM _keyed_sigs s
                           WHERE s.source = {table}.source
                             AND s.ts_ms = CAST(ROUND({table}.ts * 1000.0) AS INTEGER)
                             AND s.model = {table}.model
                             AND s.input = {table}.input
                             AND s.output = {table}.output
                             AND s.cached = {table}.cached
                             AND s.writes = {table}.writes
                       )"
                ),
                &[],
            )?;
            retired += db.changes();
        }
    }
    let _ = db.execute("DROP TABLE IF EXISTS _keyed_sigs");
    Ok(retired)
}

fn claude_index_has_complete_keys(index_path: &Path) -> bool {
    let Ok(src) = Database::open(index_path, 2.0, Mode::ReadOnly) else { return false };
    let has_table = src
        .first("SELECT 1 FROM sqlite_master WHERE type='table' AND name='canonical_keys'", &[])
        .ok()
        .flatten()
        .is_some();
    if !has_table {
        return false;
    }
    let total =
        src.first("SELECT COUNT(*) FROM canonical", &[]).ok().flatten().and_then(|r| database::int(&r[0])).unwrap_or(0);
    let keyed = src
        .first("SELECT COUNT(*) FROM canonical_keys", &[])
        .ok()
        .flatten()
        .and_then(|r| database::int(&r[0]))
        .unwrap_or(0);
    total > 0 && keyed >= total
}

fn sync_claude_index(dest: &Database, index_path: &Path, since: f64, cutoff: f64) -> Fallible<(f64, usize)> {
    let Ok(src) = Database::open(index_path, 2.0, Mode::ReadOnly) else { return Ok((since, 0)) };
    let has_keys_table = src
        .first("SELECT 1 FROM sqlite_master WHERE type='table' AND name='canonical_keys'", &[])
        .ok()
        .flatten()
        .is_some();
    let effort = if table_has_column(&src, "canonical", "effort") { "c.effort" } else { "NULL" };
    let (key, join) =
        if has_keys_table { ("ck.stable_key", "LEFT JOIN canonical_keys ck ON ck.id = c.id") } else { ("NULL", "") };
    let sql = format!(
        "SELECT c.id, c.ts, c.model, c.i, c.o, c.w5, c.w1, c.r, c.cost, c.speed, c.geo, c.tier,
                       c.project, c.session, {key}, {effort} FROM canonical c {join} WHERE c.ts >= ? ORDER BY c.ts ASC"
    );
    let Ok(rows) = src.rows(&sql, &[Value::Real(since)]) else {
        return Ok((since, 0));
    };
    let mut max_ts = since;
    let mut changed = 0usize;
    for row in rows {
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
        let session = database::blob(&row[13]);
        let stable_key = database::blob(&row[14]);
        let id = stable_claude_id(stable_key, session, ts, &model, input, output, w5, w1, cached);
        let params = [
            Value::Text(id.clone()),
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
            Value::Integer(0),
        ];
        if upsert_row(dest, cutoff, ts, &id, &params, database::text(&row[15]))? {
            changed += 1;
        }
        if ts > max_ts {
            max_ts = ts;
        }
    }
    Ok((max_ts, changed))
}

fn sync_harness_index(
    dest: &Database,
    index_path: &Path,
    source: &str,
    since: f64,
    cutoff: f64,
) -> Fallible<(f64, usize)> {
    let Ok(src) = Database::open(index_path, 2.0, Mode::ReadOnly) else { return Ok((since, 0)) };
    // A request kept in more than one copy (Antigravity's app and IDE stores) is the copy whose time is the most exact,
    // as the homepage counts it (AGY-1): GROUP BY took whichever file came first, so a request could be dated at its
    // conversation's start and take that copy's effort and project (UX-15).
    let Ok(rows) = src.rows(
        "SELECT id, ts, data FROM events WHERE rowid IN (SELECT r FROM (SELECT rowid AS r, ROW_NUMBER() OVER \
         (PARTITION BY id ORDER BY COALESCE(json_extract(data,'$.timing'),0) DESC, rowid) AS n FROM events \
         WHERE id IN (SELECT DISTINCT id FROM events WHERE ts >= ?)) WHERE n=1) ORDER BY ts ASC",
        &[Value::Real(since)],
    ) else {
        return Ok((since, 0));
    };
    let mut max_ts = since;
    let mut changed = 0usize;
    let mut magpie_seen: HashMap<(i64, String, i64, i64, i64), usize> = HashMap::new();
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
            .or_else(|| {
                Some(
                    if source == "gemini" && event.contains_key("timing") { "Antigravity" } else { tool_name(source) }
                        .to_string(),
                )
            });
        let req_model = event.get("requestedModel").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
        let provider = event.get("provider").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
        let account = event.get("account").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
        let id = if source == "magpie" {
            let bucket = ((ts * 1000.0).round() as i64, model.clone(), input, output, cached);
            let occ = magpie_seen.entry(bucket).or_insert(0);
            let out = stable_magpie_id(
                ts,
                agent.as_deref(),
                &model,
                req_model,
                provider,
                account,
                input,
                output,
                cached,
                writes,
                ms,
                ttft_ms,
                status,
                *occ,
            );
            *occ += 1;
            out
        } else {
            format!("{source}:{raw_id}")
        };
        let params = [
            Value::Text(id.clone()),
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
            Value::Integer(0),
        ];
        if upsert_row(dest, cutoff, ts, &id, &params, crate::tally::reasoning_effort(event.get("effort")))? {
            changed += 1;
        }
        if ts > max_ts {
            max_ts = ts;
        }
    }
    Ok((max_ts, changed))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TokenSplit {
    input: i64,
    cached: i64,
    writes: i64,
    output: i64,
}

fn gateway_agent_source(agent: &str) -> Option<&'static str> {
    let lower = agent.trim().to_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower.contains("claude") {
        Some("claude")
    } else if lower.contains("codex") || lower.contains("chatgpt") {
        Some("codex")
    } else if lower.contains("gemini") || lower.contains("antigravity") {
        Some("gemini")
    } else {
        None
    }
}

/// Matches local client rows (`claude`, `codex`, `gemini`) against gateway (`magpie` + `harness-gateway-v2-*`) records
/// within `[win_start, win_end]` and marks matched client rows `via_gateway = 1` so "全部来源" shows each proxied
/// request once while per-source filters still show every source's own rows (`HIST-4`).
fn mark_gateway_duplicates(db: &Database, gateway_files: &[PathBuf], win_start: f64, win_end: f64) -> Fallible<usize> {
    // Collect Magpie history rows (and optional gateway-v2 index rows) keyed by `(client_source, TokenSplit)`.
    // Each entry stores `(ts, table, magpie_id, has_project)` so we can also enrich Magpie's missing project from the
    // matched client row.
    type GwEntry = (f64, Option<(&'static str, String, bool)>);
    let mut pool: HashMap<(Option<&'static str>, TokenSplit), Vec<GwEntry>> = HashMap::new();

    for table in ["requests", "archived_requests"] {
        let rows = db.rows(
            &format!(
                "SELECT id, ts, agent, input, cached, writes, output, project FROM {table} WHERE source = 'magpie' AND ts >= ? AND ts <= ?"
            ),
            &[Value::Real(win_start), Value::Real(win_end)],
        )?;
        for row in rows {
            let Some(id) = database::text(&row[0]) else { continue };
            let ts = database::double(&row[1]).unwrap_or(0.0);
            let agent = database::text(&row[2]).unwrap_or("");
            let input = database::int(&row[3]).unwrap_or(0);
            let cached = database::int(&row[4]).unwrap_or(0);
            let writes = database::int(&row[5]).unwrap_or(0);
            let output = database::int(&row[6]).unwrap_or(0);
            let has_proj = database::text(&row[7]).is_some_and(|s| !s.is_empty());
            let split = TokenSplit { input: input + cached, cached, writes, output };
            let target = gateway_agent_source(agent);
            pool.entry((target, split)).or_default().push((ts, Some((table, id.to_string(), has_proj))));
            if writes != 0 {
                let alt = TokenSplit { input: input + cached + writes, cached, writes, output };
                pool.entry((target, alt)).or_default().push((ts, Some((table, id.to_string(), has_proj))));
            }
        }
    }

    // Also incorporate `harness-gateway-v2-*` entries if present and not already represented.
    if pool.is_empty() {
        for gw_path in gateway_files {
            let Ok(gw_db) = Database::open(gw_path, 2.0, Mode::ReadOnly) else { continue };
            let Ok(rows) = gw_db.rows(
                "SELECT agent, ts, input, cached, writes, output FROM requests WHERE ts >= ? AND ts <= ?",
                &[Value::Real(win_start), Value::Real(win_end)],
            ) else {
                continue;
            };
            for row in rows {
                let agent = database::text(&row[0]).unwrap_or("");
                let ts = database::double(&row[1]).unwrap_or(0.0);
                let split = TokenSplit {
                    input: database::int(&row[2]).unwrap_or(0),
                    cached: database::int(&row[3]).unwrap_or(0),
                    writes: database::int(&row[4]).unwrap_or(0),
                    output: database::int(&row[5]).unwrap_or(0),
                };
                pool.entry((gateway_agent_source(agent), split)).or_default().push((ts, None));
            }
        }
    }

    if pool.is_empty() {
        return Ok(0);
    }

    let mut updated = 0usize;
    let mut used_magpie: HashSet<String> = HashSet::new();

    for table in ["requests", "archived_requests"] {
        let rows = db.rows(
            &format!(
                "SELECT id, ts, source, input, cached, writes, output, project, via_gateway FROM {table} WHERE source IN ('claude', 'codex', 'gemini') AND ts >= ? AND ts <= ? ORDER BY ts ASC"
            ),
            &[Value::Real(win_start), Value::Real(win_end)],
        )?;
        for row in rows {
            let Some(id) = database::text(&row[0]) else { continue };
            let ts = database::double(&row[1]).unwrap_or(0.0);
            let source = database::text(&row[2]).unwrap_or("");
            let input = database::int(&row[3]).unwrap_or(0);
            let cached = database::int(&row[4]).unwrap_or(0);
            let writes = database::int(&row[5]).unwrap_or(0);
            let output = database::int(&row[6]).unwrap_or(0);
            let project = database::text(&row[7]).map(String::from);
            let already = database::int(&row[8]).unwrap_or(0) != 0;

            let src_tag: Option<&'static str> = match source {
                "claude" => Some("claude"),
                "codex" => Some("codex"),
                "gemini" => Some("gemini"),
                _ => None,
            };
            let primary = TokenSplit { input: input + cached, cached, writes, output };
            let alt = TokenSplit { input: input + cached + writes, cached, writes, output };

            let mut matched_magpie: Option<(&'static str, String, bool)> = None;
            let mut matched = false;
            'search: for agent_key in [src_tag, None] {
                for split in [primary, alt] {
                    if let Some(entries) = pool.get_mut(&(agent_key, split)) {
                        let mut best_idx: Option<usize> = None;
                        let mut best_diff = f64::INFINITY;
                        for (idx, (gw_ts, meta)) in entries.iter().enumerate() {
                            if let Some((_, ref mid, _)) = *meta
                                && used_magpie.contains(mid)
                            {
                                continue;
                            }
                            let diff = (gw_ts - ts).abs();
                            if diff <= GATEWAY_MATCH_WINDOW_SECS && diff < best_diff {
                                best_diff = diff;
                                best_idx = Some(idx);
                            }
                        }
                        if let Some(idx) = best_idx {
                            let (_, meta) = entries.remove(idx);
                            if let Some((m_table, m_id, m_has_proj)) = meta {
                                used_magpie.insert(m_id.clone());
                                matched_magpie = Some((m_table, m_id, m_has_proj));
                            }
                            matched = true;
                            break 'search;
                        }
                    }
                }
            }

            if matched && !already {
                db.run(&format!("UPDATE {table} SET via_gateway = 1 WHERE id = ?"), &[Value::Text(id.to_string())])?;
                updated += 1;
            }
            if let (Some(proj), Some((m_table, m_id, false))) = (project, matched_magpie) {
                db.run(
                    &format!("UPDATE {m_table} SET project = ? WHERE id = ? AND project IS NULL"),
                    &[Value::Text(proj), Value::Text(m_id)],
                )?;
                updated += 1;
            }
        }
    }
    Ok(updated)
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

fn escape_like(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 4);
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn default_codex_root() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("CODEX_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    std::env::var("HOME").ok().map(|home| PathBuf::from(home).join(".codex"))
}

fn default_time_zone() -> Option<String> {
    for key in ["OCX_TIMEZONE", "TZ"] {
        if let Ok(name) = std::env::var(key) {
            let trimmed = name.trim();
            if !trimmed.is_empty() && jiff::tz::TimeZone::get(trimmed).is_ok() {
                return Some(trimmed.to_string());
            }
        }
    }
    jiff::tz::TimeZone::system().iana_name().map(String::from)
}

fn get_codex_names<'a>(
    slot: &'a mut Option<HashMap<String, String>>,
    codex_root: Option<&Path>,
) -> &'a HashMap<String, String> {
    slot.get_or_insert_with(|| codex_root.map(harness::codex_names).unwrap_or_default())
}

fn resolve_chat_project(raw: Option<String>, codex_names: &HashMap<String, String>) -> Option<String> {
    let text = raw?;
    if let Some(key) = text.strip_prefix(harness::CHAT_MARK) {
        Some(
            codex_names.get(key).cloned().unwrap_or_else(|| {
                if key.starts_with("g-p-") { "ChatGPT 项目".into() } else { "ChatGPT 对话".into() }
            }),
        )
    } else {
        Some(text)
    }
}

/// Queries per-request history across hot (`requests`) and/or archived (`archived_requests`) tables, read-only.
pub fn query(state_dir: &Path, request: &HistoryQuery) -> Object {
    let codex_root = default_codex_root();
    let tz = default_time_zone();
    query_with_options(state_dir, request, codex_root.as_deref(), tz.as_deref())
}

/// Parameterized variant for explicit Codex root and counting timezone (used by callers with Runtime and tests).
pub fn query_with_options(
    state_dir: &Path,
    request: &HistoryQuery,
    codex_root: Option<&Path>,
    time_zone: Option<&str>,
) -> Object {
    let q = request.normalized();
    let Some(db) = open_ro(state_dir) else {
        return empty_result(time_zone);
    };
    // Hold a single read snapshot until this connection drops. Rows may otherwise move
    // from hot to archive between counting the two tables and fetching the actual page.
    if db.execute("BEGIN DEFERRED").is_err() {
        return empty_result(time_zone);
    }

    let has_via_gateway =
        table_has_column(&db, "requests", "via_gateway") && table_has_column(&db, "archived_requests", "via_gateway");
    let has_effort = table_has_column(&db, "request_efforts", "effort");
    let hide_gateway_dup = q.source.is_none() && has_via_gateway;

    let visible_count = |table| {
        let count = count_table(&db, table);
        if hide_gateway_dup { count.saturating_sub(count_where(&db, table, "via_gateway != 0")) } else { count }
    };
    let hot_count = visible_count("requests");
    let archived_count = visible_count("archived_requests");
    let last_archived = meta_f64(&db, "last_archive_at");
    let sources = available_sources(&db);

    // Load `codex_names` up-front if searching by keyword (so searching by resolved ChatGPT project/chat name matches in
    // SQL), otherwise lazily only when a returned row carries `CHAT_MARK` (`HIST-3`).
    let mut codex_names: Option<HashMap<String, String>> = None;

    let mut clauses: Vec<String> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    if hide_gateway_dup {
        clauses.push("via_gateway = 0".to_string());
    }
    if let Some(source) = &q.source {
        clauses.push("source = ?".to_string());
        args.push(Value::Text(source.clone()));
    }
    if let Some(since) = q.since {
        clauses.push("ts >= ?".to_string());
        args.push(Value::Real(since));
    }
    if let Some(until) = q.until {
        clauses.push("ts <= ?".to_string());
        args.push(Value::Real(until));
    }
    if let Some(term) = &q.q {
        let lower = term.to_lowercase();
        let pattern = format!("%{}%", escape_like(&lower));
        let mut or_parts = vec![
            "LOWER(model) LIKE ? ESCAPE '\\'".to_string(),
            "LOWER(COALESCE(requested_model,'')) LIKE ? ESCAPE '\\'".to_string(),
            "LOWER(COALESCE(provider,'')) LIKE ? ESCAPE '\\'".to_string(),
            "LOWER(COALESCE(account,'')) LIKE ? ESCAPE '\\'".to_string(),
            "LOWER(COALESCE(agent,'')) LIKE ? ESCAPE '\\'".to_string(),
            "LOWER(COALESCE(project,'')) LIKE ? ESCAPE '\\'".to_string(),
            "LOWER(source) LIKE ? ESCAPE '\\'".to_string(),
        ];
        for _ in 0..or_parts.len() {
            args.push(Value::Text(pattern.clone()));
        }
        // Match the same display name as the source picker, even when the request carries no agent.
        for source in &sources {
            if let Some(id) = source.get("id").and_then(Json::as_str)
                && tool_name(id).to_lowercase().contains(&lower)
                && !id.to_lowercase().contains(&lower)
            {
                or_parts.push("source = ?".into());
                args.push(Value::Text(id.to_owned()));
            }
        }
        // Match resolved ChatGPT project/chat titles dynamically (`HIST-3`).
        let names = get_codex_names(&mut codex_names, codex_root);
        let matched_markers: Vec<Json> = names
            .iter()
            .filter(|(_, title)| title.to_lowercase().contains(&lower))
            .map(|(k, _)| Json::from(format!("{}{k}", harness::CHAT_MARK)))
            .collect();
        if !matched_markers.is_empty() {
            // One bound value regardless of how many matching titles the user has.
            or_parts.push("project IN (SELECT value FROM json_each(?))".into());
            args.push(Value::Text(Json::Array(matched_markers).serialized()));
        }
        if "chatgpt 项目".contains(&lower) {
            or_parts.push("project LIKE ? ESCAPE '\\'".to_string());
            args.push(Value::Text(format!("{}g-p-%", harness::CHAT_MARK)));
        }
        if "chatgpt 对话".contains(&lower) {
            or_parts.push("(project LIKE ? ESCAPE '\\' AND project NOT LIKE ? ESCAPE '\\')".to_string());
            args.push(Value::Text(format!("{}%", harness::CHAT_MARK)));
            args.push(Value::Text(format!("{}g-p-%", harness::CHAT_MARK)));
        }
        clauses.push(format!("({})", or_parts.join(" OR ")));
    }
    let where_sql = if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) };

    let tables: &[(&str, bool)] = match q.scope.as_str() {
        "recent" => &[("requests", false)],
        "archived" => &[("archived_requests", true)],
        _ => &[("requests", false), ("archived_requests", true)],
    };

    // With only gateway deduplication applied, the two badges already hold these counts.
    let total: usize = tables
        .iter()
        .map(|(table, archived)| {
            if clauses.len() == usize::from(hide_gateway_dup) {
                return if *archived { archived_count } else { hot_count };
            }
            db.first(&format!("SELECT COUNT(*) FROM {table}{where_sql}"), &args)
                .ok()
                .flatten()
                .and_then(|row| database::int(&row[0]))
                .unwrap_or(0)
                .max(0) as usize
        })
        .sum();

    let mut page_clauses = clauses;
    let mut page_args = args;
    let use_cursor = q.before_ts.is_some();
    if let Some(before_ts) = q.before_ts {
        if let Some(before_id) = &q.before_id {
            page_clauses.push("(ts, id) < (?, ?)".to_string());
            page_args.push(Value::Real(before_ts));
            page_args.push(Value::Text(before_id.clone()));
        } else {
            page_clauses.push("ts < ?".to_string());
            page_args.push(Value::Real(before_ts));
        }
    }
    let page_where =
        if page_clauses.is_empty() { String::new() } else { format!(" WHERE {}", page_clauses.join(" AND ")) };

    // Both branches have matching (ts, id) indexes. SQLite can merge them in order
    // and skip directly in the query, without allocating offset + limit rows in Rust.
    let mut branches = Vec::new();
    let mut bindings = Vec::new();
    for &(table, is_archived) in tables {
        bindings.extend_from_slice(&page_args);
        let effort = if has_effort {
            format!("(SELECT e.effort FROM request_efforts e WHERE e.id={table}.id)")
        } else {
            "NULL".into()
        };
        branches.push(format!(
            "SELECT id, ts, source, agent, model, requested_model, provider, account, protocol, auth, input, output, cached, writes, cost, ms, ttft_ms, status, project, {effort}, {} FROM {table}{page_where}",
            i64::from(is_archived)
        ));
    }
    let sql = format!("{} ORDER BY ts DESC, id DESC LIMIT ? OFFSET ?", branches.join(" UNION ALL "));
    let offset = if use_cursor { 0 } else { q.offset };
    bindings.extend([Value::Integer((q.limit + 1) as i64), Value::Integer(offset.min(total) as i64)]);
    let mut merged_rows = if offset >= total { vec![] } else { db.rows(&sql, &bindings).unwrap_or_default() };
    let has_more = merged_rows.len() > q.limit;
    if has_more {
        merged_rows.truncate(q.limit);
    }

    let mut items: Vec<Json> = Vec::with_capacity(merged_rows.len());
    for row in merged_rows {
        let archived = database::int(&row[20]) == Some(1);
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
        let raw_project = database::text(&row[18]).map(String::from);
        let project = if raw_project.as_deref().is_some_and(|p| p.starts_with(harness::CHAT_MARK)) {
            let names = get_codex_names(&mut codex_names, codex_root);
            resolve_chat_project(raw_project, names)
        } else {
            raw_project
        };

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
        if let Some(effort) = database::text(&row[19]) {
            item.insert("effort", effort);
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
    if let Some(tz) = time_zone {
        out.insert("timeZone", tz);
    }
    out
}

fn empty_result(time_zone: Option<&str>) -> Object {
    let mut out = object! {
        "items" => Json::Array(vec![]),
        "total" => 0,
        "hotCount" => 0,
        "archivedCount" => 0,
        "hasMore" => false,
        "sources" => Json::Array(vec![]),
    };
    if let Some(tz) = time_zone {
        out.insert("timeZone", tz);
    }
    out
}

fn count_table(db: &Database, table: &str) -> usize {
    db.first(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .ok()
        .flatten()
        .and_then(|row| database::int(&row[0]))
        .unwrap_or(0)
        .max(0) as usize
}

fn count_where(db: &Database, table: &str, predicate: &str) -> usize {
    db.first(&format!("SELECT COUNT(*) FROM {table} WHERE {predicate}"), &[])
        .ok()
        .flatten()
        .and_then(|row| database::int(&row[0]))
        .unwrap_or(0)
        .max(0) as usize
}

fn available_sources(db: &Database) -> Vec<Json> {
    let mut seen: HashMap<String, ()> = HashMap::new();
    for table in ["requests", "archived_requests"] {
        // Seek to the next distinct source in the leading column of the source/ts/id
        // index. SELECT DISTINCT walks every request even for just two active tools.
        let sql = format!(
            "WITH RECURSIVE tools(src) AS (
                SELECT MIN(source) FROM {table}
                UNION ALL
                SELECT (SELECT MIN(source) FROM {table} WHERE source > tools.src)
                FROM tools WHERE src IS NOT NULL
            ) SELECT src FROM tools WHERE src IS NOT NULL"
        );
        if let Ok(rows) = db.rows(&sql, &[]) {
            for row in rows {
                if let Some(src) = database::text(&row[0]) {
                    seen.insert(src.to_string(), ());
                }
            }
        }
    }
    let order = [
        "opencodex",
        "magpie",
        "claude",
        "codex",
        "cursor",
        "deepseek-harness",
        "gemini",
        "opencode",
        "qoder",
        "workbuddy",
    ];
    let mut list: Vec<String> = seen.into_keys().collect();
    list.sort();
    list.sort_by_key(|src| order.iter().position(|o| o == src).unwrap_or(order.len()));
    list.into_iter()
        .map(|src| {
            Json::Object(object! {
                "id" => src.as_str(),
                "name" => tool_name(&src),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "starmeter-history-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn antigravity_history_keeps_the_gemini_source_and_each_requests_level() {
        let root = temp_dir("antigravity-effort");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let path = cache.join(format!("{}test.sqlite3", harness::GEMINI_INDEX_PREFIX));
        let db = Database::open(&path, 5.0, Mode::ReadWrite).unwrap();
        db.execute("CREATE TABLE events(id TEXT, ts REAL, data TEXT)").unwrap();
        for (id, ts, details) in [
            ("older", 100.0, r#"{"timing":2,"model":"gemini-4-neon","effort":"medium"}"#),
            ("newer", 200.0, r#"{"timing":3,"model":"gemini-4-neon","effort":"high"}"#),
            ("cli", 300.0, r#"{"model":"gemini-4-neon"}"#),
        ] {
            db.run(
                "INSERT INTO events VALUES(?,?,?)",
                &[Value::Text(id.into()), Value::Real(ts), Value::Text(details.into())],
            )
            .unwrap();
        }
        sync_and_archive(&state, &cache, 301.0, true).unwrap();
        // An existing install already has rows, effort metadata and a watermark, but shows the old generic agent.
        let archive = open_rw(&state).unwrap();
        archive.execute("UPDATE requests SET agent='Gemini'; UPDATE meta SET key=replace(key, ':agent-v2', '') WHERE key LIKE 'wm:%:agent-v2'").unwrap();
        drop(archive);
        sync_and_archive(&state, &cache, 305.0, true).unwrap();
        let result = query(&state, &HistoryQuery::default());
        let items = result.get("items").and_then(Json::as_array).unwrap();
        assert_eq!(items.len(), 3);
        for (item, (agent, effort)) in
            items.iter().zip([("Gemini", None), ("Antigravity", Some("high")), ("Antigravity", Some("medium"))])
        {
            assert_eq!(item.get("source").and_then(Json::as_str), Some("gemini"));
            assert_eq!(item.get("agent").and_then(Json::as_str), Some(agent));
            assert_eq!(item.get("effort").and_then(Json::as_str), effort);
        }
        drop(db);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn syncs_magpie_metadata_archives_old_rows_and_queries_both() {
        let root = temp_dir("magpie");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let magpie_db_path = cache.join("harness-v8-magpie-abcdef123456.sqlite3");
        let mdb = Database::open(&magpie_db_path, 5.0, Mode::ReadWrite).unwrap();
        mdb.execute("CREATE TABLE events(id TEXT, file TEXT, ts REAL, data TEXT)").unwrap();

        let now = 1_760_000_000.0;
        let recent_ts = now - 60.0;
        let old_ts = now - 40.0 * 86_400.0;

        let recent_event = object! {
            "id" => "m1",
            "timestamp" => recent_ts,
            "agent" => "Claude Desktop",
            "model" => "gemini-4-carbon",
            "requestedModel" => "google/gemini-4-carbon",
            "effort" => "high",
            "provider" => "Google Gemini",
            "account" => "generative",
            "protocol" => "Anthropic -> Chat",
            "auth" => "API",
            "input" => 3000,
            "output" => 544,
            "cached" => 404000,
            "writes" => 0,
            "cost" => 0.058,
            "ms" => 17000.0,
            "ttftMs" => 8400.0,
            "status" => 200,
        };
        let old_event = object! {
            "id" => "m0",
            "timestamp" => old_ts,
            "agent" => "Codex",
            "model" => "gpt-6.1-terra",
            "requestedModel" => "gpt-6.1-terra",
            "provider" => "ChatGPT",
            "account" => "chatgpt.com",
            "protocol" => "Responses - WS",
            "auth" => "订阅账号",
            "input" => 1000,
            "output" => 71,
            "cached" => 247000,
            "writes" => 0,
            "cost" => 0.014,
            "ms" => 2900.0,
            "ttftMs" => 2000.0,
            "status" => 200,
        };
        mdb.run(
            "INSERT INTO events VALUES ('m1','f1',?,?)",
            &[Value::Real(recent_ts), Value::Text(Json::Object(recent_event).to_string())],
        )
        .unwrap();
        mdb.run(
            "INSERT INTO events VALUES ('m0','f1',?,?)",
            &[Value::Real(old_ts), Value::Text(Json::Object(old_event).to_string())],
        )
        .unwrap();
        drop(mdb);

        sync_and_archive(&state, &cache, now, true).unwrap();

        let all = query(&state, &HistoryQuery::default());
        assert_eq!(all.get("total").and_then(Json::integer), Some(2));
        assert_eq!(all.get("hotCount").and_then(Json::integer), Some(1));
        assert_eq!(all.get("archivedCount").and_then(Json::integer), Some(1));
        let items = all.get("items").and_then(Json::as_array).unwrap();
        assert_eq!(items.len(), 2);
        let newest = items[0].as_object().unwrap();
        assert_eq!(newest.get("agent").and_then(Json::as_str), Some("Claude Desktop"));
        assert_eq!(newest.get("requestedModel").and_then(Json::as_str), Some("google/gemini-4-carbon"));
        assert_eq!(newest.get("effort").and_then(Json::as_str), Some("high"));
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
            query(&state, &HistoryQuery { scope: "archived".into(), q: Some("terra".into()), ..Default::default() });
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

        let claude_db_path = cache.join("claude-app-usage-v6-abcdef123456.sqlite3");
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

        let page1 = query(&state, &HistoryQuery { limit: 2, ..Default::default() });
        let items1 = page1.get("items").and_then(Json::as_array).unwrap();
        let ids1: Vec<&str> =
            items1.iter().map(|v| v.as_object().unwrap().get("id").and_then(Json::as_str).unwrap()).collect();
        assert_eq!(ids1, vec!["r4", "r3"]);
        assert_eq!(page1.get("hasMore").and_then(Json::as_bool), Some(true));

        let last = items1.last().unwrap().as_object().unwrap();
        let cursor_ts = last.get("ts").and_then(Json::number).unwrap();
        let cursor_id = last.get("id").and_then(Json::as_str).unwrap().to_string();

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

    #[test]
    fn stable_keys_survive_claude_canonical_rebuild_and_magpie_truncation() {
        let root = temp_dir("stable-keys");
        let state = root.join("state");
        let cache = root.join("cache");
        let logs = root.join("logs");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(&logs).unwrap();

        let claude_db = cache.join("claude-app-usage-v6-112233445566.sqlite3");
        let log1 = logs.join("old.jsonl");
        let log2 = logs.join("keep.jsonl");
        std::fs::write(
            &log1,
            "{\"type\":\"assistant\",\"sessionId\":\"s1\",\"timestamp\":\"2026-11-01T10:00:00Z\",\"perTurnEffort\":\"medium\",\"requestId\":\"req_old\",\"message\":{\"id\":\"msg_old\",\"model\":\"claude-sonnet-4-5-20250929\",\"usage\":{\"input_tokens\":100,\"output_tokens\":10}}}\n",
        )
        .unwrap();
        std::fs::write(
            &log2,
            "{\"type\":\"assistant\",\"sessionId\":\"s2\",\"timestamp\":\"2026-11-10T10:00:00Z\",\"requestId\":\"req_keep\",\"message\":{\"id\":\"msg_keep\",\"model\":\"claude-sonnet-4-5-20250929\",\"usage\":{\"input_tokens\":200,\"output_tokens\":20}}}\n",
        )
        .unwrap();

        let files1 = vec![log1.to_string_lossy().into_owned(), log2.to_string_lossy().into_owned()];
        crate::claude_usage::read_events(&files1, &claude_db, None, 0.0, f64::INFINITY, None).unwrap();
        let now = 1_794_500_000.0;
        sync_and_archive(&state, &cache, now, true).unwrap();
        assert_eq!(query(&state, &HistoryQuery::default()).get("total").and_then(Json::integer), Some(2));

        let first = query(&state, &HistoryQuery::default());
        assert!(
            first
                .get("items")
                .and_then(Json::as_array)
                .unwrap()
                .iter()
                .any(|item| item.get("effort").and_then(Json::as_str) == Some("medium"))
        );

        // Delete old transcript (triggers canonical full rebuild starting at id=0!) and add a brand-new transcript.
        std::fs::remove_file(&log1).unwrap();
        let log3 = logs.join("new.jsonl");
        std::fs::write(
            &log3,
            "{\"type\":\"assistant\",\"sessionId\":\"s3\",\"timestamp\":\"2026-11-11T10:00:00Z\",\"requestId\":\"req_new\",\"message\":{\"id\":\"msg_new\",\"model\":\"claude-opus-4-5-20251101\",\"usage\":{\"input_tokens\":300,\"output_tokens\":30}}}\n",
        )
        .unwrap();
        let files2 = vec![log2.to_string_lossy().into_owned(), log3.to_string_lossy().into_owned()];
        crate::claude_usage::read_events(&files2, &claude_db, None, 0.0, f64::INFINITY, None).unwrap();

        sync_and_archive(&state, &cache, now + 10.0, true).unwrap();
        // All 3 distinct requests (old + keep + new) must remain intact with zero overwrite or duplication!
        let page = query(&state, &HistoryQuery::default());
        assert_eq!(page.get("total").and_then(Json::integer), Some(3));
        let outputs: Vec<i64> = page
            .get("items")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|r| r.as_object().unwrap().get("output").and_then(Json::integer).unwrap())
            .collect();
        assert_eq!(outputs, vec![30, 20, 10]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upsert_removes_cross_table_duplicates_across_archive_cutoff() {
        let root = temp_dir("hist-2");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let claude_db_path = cache.join("claude-app-usage-v6-abcdef123456.sqlite3");
        let cdb = Database::open(&claude_db_path, 5.0, Mode::ReadWrite).unwrap();
        cdb.execute(
            "CREATE TABLE canonical(id INTEGER PRIMARY KEY,ts REAL,model TEXT,i INTEGER,o INTEGER,w5 INTEGER,w1 INTEGER,r INTEGER,cost REAL,speed TEXT,geo TEXT,tier TEXT,session BLOB,project TEXT);",
        )
        .unwrap();
        let t0 = 1_760_000_000.0;
        let row_ts = t0 - 29.0 * 86_400.0;
        cdb.run(
            "INSERT INTO canonical VALUES (0,?,'claude-sonnet-4-5-20250929',1000,200,0,0,0,0.01,'standard','global','standard',X'01','demo')",
            &[Value::Real(row_ts)],
        )
        .unwrap();
        drop(cdb);

        // Day 29: lands in hot `requests`.
        sync_and_archive(&state, &cache, t0, true).unwrap();
        let before = query(&state, &HistoryQuery::default());
        assert_eq!(before.get("hotCount").and_then(Json::integer), Some(1));
        assert_eq!(before.get("archivedCount").and_then(Json::integer), Some(0));

        // Day 31: re-sync crosses the 30-day cutoff — row moves to `archived_requests` and MUST be deleted from `requests`.
        sync_and_archive(&state, &cache, t0 + 2.0 * 86_400.0, true).unwrap();
        let after = query(&state, &HistoryQuery::default());
        assert_eq!(after.get("total").and_then(Json::integer), Some(1));
        assert_eq!(after.get("hotCount").and_then(Json::integer), Some(0));
        assert_eq!(after.get("archivedCount").and_then(Json::integer), Some(1));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn title_search_includes_every_matching_conversation_across_archives() {
        let root = temp_dir("many-titles");
        let db = open_rw(&root).unwrap();
        let mut titles = String::new();
        for i in 0..130 {
            let table = if i % 2 == 0 { "requests" } else { "archived_requests" };
            let id = format!("row-{i:03}");
            titles.push_str(&format!(r#"{{"id":"{id}","thread_name":"周报 {i}"}}"#));
            titles.push('\n');
            db.run(
                &format!(
                    "INSERT INTO {table}(id,ts,source,model,input,output,cached,writes,project,via_gateway)
                          VALUES (?,100,'codex','m',1,2,0,0,?,?)"
                ),
                &[
                    Value::Text(id.clone()),
                    Value::Text(format!("{}{id}", harness::CHAT_MARK)),
                    Value::Integer(i64::from(i == 1)),
                ],
            )
            .unwrap();
        }
        drop(db);
        std::fs::write(root.join("session_index.jsonl"), titles).unwrap();
        let run = |query: HistoryQuery| query_with_options(&root, &query, Some(&root), None);
        let q = HistoryQuery { q: Some("周报".into()), limit: 3, offset: 63, ..Default::default() };
        let page = run(q.clone());
        assert_eq!(page.get("total").and_then(Json::integer), Some(129));
        assert_eq!(page.get("hotCount").and_then(Json::integer), Some(65));
        assert_eq!(page.get("archivedCount").and_then(Json::integer), Some(64));
        let ids = |page: &Object| {
            page.get("items")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.get("id").unwrap().as_str().unwrap().to_string())
                .collect::<Vec<String>>()
        };
        assert_eq!(ids(&page), ["row-066", "row-065", "row-064"]);
        let by_cursor = run(HistoryQuery { before_ts: Some(100.0), before_id: Some("row-067".into()), ..q.clone() });
        assert_eq!(ids(&by_cursor), ids(&page));
        let source = run(HistoryQuery { scope: "archived".into(), source: Some("codex".into()), ..q });
        assert_eq!(ids(&source), ["row-003", "row-001"]);
        assert_eq!(source.get("hasMore").and_then(Json::as_bool), Some(false));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn r22_history_finds_the_tool_name_shown_even_on_rows_without_agent_metadata() {
        let root = temp_dir("tool-search");
        let db = open_rw(&root).unwrap();
        for (table, source) in [("requests", "codex"), ("archived_requests", "cursor")] {
            db.run(
                &format!(
                    "INSERT INTO {table}(id,ts,source,model,input,output,cached,writes) VALUES (?,100,?,'m',1,2,0,0)"
                ),
                &[Value::Text(source.into()), Value::Text(source.into())],
            )
            .unwrap();
        }
        drop(db);
        for (term, source) in [("chatgpt", "codex"), ("Grok Build", "cursor"), ("codex", "codex")] {
            let page =
                query_with_options(&root, &HistoryQuery { q: Some(term.into()), ..Default::default() }, None, None);
            assert_eq!(page.get("total").and_then(Json::integer), Some(1), "{term}");
            let item = &page.get("items").unwrap().as_array().unwrap()[0];
            assert_eq!(item.get("source").and_then(Json::as_str), Some(source));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_history_offset_beyond_the_end_always_returns_an_empty_page() {
        let root = temp_dir("huge-offset");
        drop(open_rw(&root).unwrap());
        let p = query(&root, &HistoryQuery { offset: usize::MAX, ..Default::default() });
        assert_eq!(p.get("total").and_then(Json::integer), Some(0));
        assert!(p.get("items").and_then(Json::as_array).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resolves_chatgpt_project_and_chat_names_at_query_time_and_search() {
        let root = temp_dir("hist-3");
        let state = root.join("state");
        let codex_root = root.join("codex");
        std::fs::create_dir_all(&codex_root).unwrap();
        std::fs::write(
            codex_root.join(".codex-global-state.json"),
            r#"{"local-projects":{"g-p-abc123":{"name":"论文润色"}}}"#,
        )
        .unwrap();
        std::fs::write(codex_root.join("session_index.jsonl"), "{\"id\":\"thr_xyz\",\"thread_name\":\"重构架构\"}\n")
            .unwrap();

        let db = open_rw(&state).unwrap();
        let now = 1_760_000_000.0;
        let rows = [
            ("c1", now - 10.0, format!("{}g-p-abc123", harness::CHAT_MARK)),
            ("c2", now - 20.0, format!("{}thr_xyz", harness::CHAT_MARK)),
            ("c3", now - 30.0, format!("{}g-p-unknown", harness::CHAT_MARK)),
            ("c4", now - 40.0, format!("{}thr_unknown", harness::CHAT_MARK)),
        ];
        for (id, ts, proj) in rows {
            db.run(
                "INSERT INTO requests(id,ts,source,agent,model,input,output,cached,writes,project) VALUES (?,?,?,?,?,?,?,?,?,?)",
                &[
                    Value::Text(id.into()),
                    Value::Real(ts),
                    Value::Text("codex".into()),
                    Value::Text("ChatGPT".into()),
                    Value::Text("gpt-5.4".into()),
                    Value::Integer(100),
                    Value::Integer(20),
                    Value::Integer(0),
                    Value::Integer(0),
                    Value::Text(proj),
                ],
            )
            .unwrap();
        }
        drop(db);

        let all = query_with_options(&state, &HistoryQuery::default(), Some(&codex_root), Some("Asia/Shanghai"));
        assert_eq!(all.get("timeZone").and_then(Json::as_str), Some("Asia/Shanghai"));
        let projects: Vec<&str> = all
            .get("items")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|r| r.as_object().unwrap().get("project").and_then(Json::as_str).unwrap())
            .collect();
        assert_eq!(projects, vec!["论文润色", "重构架构", "ChatGPT 项目", "ChatGPT 对话"]);

        // Searching by the resolved Chinese project name matches in SQL!
        let found = query_with_options(
            &state,
            &HistoryQuery { q: Some("论文润色".into()), ..Default::default() },
            Some(&codex_root),
            None,
        );
        assert_eq!(found.get("total").and_then(Json::integer), Some(1));
        assert_eq!(
            found.get("items").and_then(Json::as_array).unwrap()[0]
                .as_object()
                .unwrap()
                .get("id")
                .and_then(Json::as_str),
            Some("c1")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_request_in_two_copies_takes_the_most_exactly_timed_one() {
        // Antigravity's app copy only knows when its conversation began; the IDE's knows the request (UX-15).
        let root = temp_dir("hist-copies");
        let state = root.join("state");
        std::fs::create_dir_all(&root).unwrap();
        let index = root.join("harness-gemini.sqlite3");
        let now = 1_760_000_000.0;
        {
            let src = Database::open(&index, 5.0, Mode::ReadWrite).unwrap();
            src.execute("CREATE TABLE events(id TEXT, file TEXT, ts REAL, data TEXT, PRIMARY KEY(id, file));").unwrap();
            for (file, ts, timing) in [("app", now - 86_400.0, 1), ("ide", now - 3_600.0, 3)] {
                src.run(
                    "INSERT INTO events VALUES (?,?,?,?)",
                    &[
                        Value::Text("r1".into()),
                        Value::Text(file.into()),
                        Value::Real(ts),
                        Value::Text(format!(
                            r#"{{"model":"gemini-4-neon","input":100,"output":10,"timing":{timing}}}"#
                        )),
                    ],
                )
                .unwrap();
            }
        }
        let db = open_rw(&state).unwrap();
        sync_harness_index(&db, &index, "gemini", 0.0, now - 30.0 * 86_400.0).unwrap();
        let rows = db.rows("SELECT ts FROM requests UNION ALL SELECT ts FROM archived_requests", &[]).unwrap();
        assert_eq!(rows.len(), 1, "one request");
        assert_eq!(database::double(&rows[0][0]), Some(now - 3_600.0), "dated by the IDE's copy");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deduplicates_gateway_proxied_requests_in_all_sources_only() {
        let root = temp_dir("hist-4");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let now = 1_760_000_000.0;
        let ts = now - 30.0;

        // Same request recorded in both Magpie and Claude indexes.
        let magpie_db_path = cache.join("harness-v8-magpie-abcdef123456.sqlite3");
        let mdb = Database::open(&magpie_db_path, 5.0, Mode::ReadWrite).unwrap();
        mdb.execute("CREATE TABLE events(id TEXT, file TEXT, ts REAL, data TEXT)").unwrap();
        let me = object! {
            "id" => "m1", "timestamp" => ts, "agent" => "Claude Code", "model" => "claude-sonnet-4-5-20250929",
            "provider" => "Anthropic", "input" => 1000, "output" => 250, "cached" => 50000, "writes" => 0,
            "cost" => 0.02, "ms" => 4000.0, "ttftMs" => 1000.0, "status" => 200,
        };
        mdb.run(
            "INSERT INTO events VALUES ('m1','f1',?,?)",
            &[Value::Real(ts), Value::Text(Json::Object(me).to_string())],
        )
        .unwrap();
        drop(mdb);

        let claude_db_path = cache.join("claude-app-usage-v6-abcdef123456.sqlite3");
        let cdb = Database::open(&claude_db_path, 5.0, Mode::ReadWrite).unwrap();
        cdb.execute(
            "CREATE TABLE canonical(id INTEGER PRIMARY KEY,ts REAL,model TEXT,i INTEGER,o INTEGER,w5 INTEGER,w1 INTEGER,r INTEGER,cost REAL,speed TEXT,geo TEXT,tier TEXT,session BLOB,project TEXT);",
        )
        .unwrap();
        cdb.run(
            "INSERT INTO canonical VALUES (0,?,'claude-sonnet-4-5-20250929',1000,250,0,0,50000,0.02,'standard','global','standard',X'01','my-proj')",
            &[Value::Real(ts + 1.0)],
        )
        .unwrap();
        drop(cdb);

        sync_and_archive(&state, &cache, now, true).unwrap();

        // "全部来源" deduplicates to 1 rich Magpie row (enriched with project from Claude)!
        let all = query(&state, &HistoryQuery::default());
        assert_eq!(all.get("total").and_then(Json::integer), Some(1));
        let row = all.get("items").and_then(Json::as_array).unwrap()[0].as_object().unwrap();
        assert_eq!(row.get("source").and_then(Json::as_str), Some("magpie"));
        assert_eq!(row.get("project").and_then(Json::as_str), Some("my-proj"));

        // Filtering explicitly by Claude still shows Claude's own row.
        let claude_only = query(&state, &HistoryQuery { source: Some("claude".into()), ..Default::default() });
        assert_eq!(claude_only.get("total").and_then(Json::integer), Some(1));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn escapes_sql_like_wildcards_in_keyword_search() {
        let root = temp_dir("hist-7-like");
        let state = root.join("state");
        let db = open_rw(&state).unwrap();
        let now = 1_760_000_000.0;
        for (id, model) in [("a", "gpt-5_alpha"), ("b", "gpt-5Xalpha"), ("c", "100%_fast")] {
            db.run(
                "INSERT INTO requests(id,ts,source,agent,model,input,output,cached,writes) VALUES (?,?,?,?,?,?,?,?,?)",
                &[
                    Value::Text(id.into()),
                    Value::Real(now),
                    Value::Text("codex".into()),
                    Value::Text("ChatGPT".into()),
                    Value::Text(model.into()),
                    Value::Integer(10),
                    Value::Integer(5),
                    Value::Integer(0),
                    Value::Integer(0),
                ],
            )
            .unwrap();
        }
        drop(db);

        let underscore = query(&state, &HistoryQuery { q: Some("5_alpha".into()), ..Default::default() });
        assert_eq!(underscore.get("total").and_then(Json::integer), Some(1));
        let percent = query(&state, &HistoryQuery { q: Some("100%".into()), ..Default::default() });
        assert_eq!(percent.get("total").and_then(Json::integer), Some(1));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn upgrades_old_claude_index_without_keys_to_unified_stable_keys_with_zero_duplicates() {
        let root = temp_dir("hist-8");
        let state = root.join("state");
        let cache = root.join("cache");
        let logs = root.join("logs");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(&logs).unwrap();

        let claude_db = cache.join("claude-app-usage-v6-112233445566.sqlite3");
        let log1 = logs.join("s1.jsonl");
        std::fs::write(
            &log1,
            "{\"type\":\"assistant\",\"sessionId\":\"s1\",\"timestamp\":\"2026-11-10T10:00:00Z\",\"requestId\":\"req_1\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-sonnet-4-5-20250929\",\"usage\":{\"input_tokens\":100,\"output_tokens\":25}}}\n",
        )
        .unwrap();
        let files = vec![log1.to_string_lossy().into_owned()];
        crate::claude_usage::read_events(&files, &claude_db, None, 0.0, f64::INFINITY, None).unwrap();

        // Simulate an older v5 index that had `canonical` + `records` but NO `canonical_keys` rows yet.
        let cdb = Database::open(&claude_db, 5.0, Mode::ReadWrite).unwrap();
        cdb.run("DELETE FROM canonical_keys", &[]).unwrap();
        drop(cdb);

        let now = 1_794_500_000.0;
        sync_and_archive(&state, &cache, now, true).unwrap();
        let before = query(&state, &HistoryQuery::default());
        assert_eq!(before.get("total").and_then(Json::integer), Some(1));
        let old_id = before.get("items").and_then(Json::as_array).unwrap()[0]
            .as_object()
            .unwrap()
            .get("id")
            .and_then(Json::as_str)
            .unwrap()
            .to_string();
        assert!(old_id.starts_with("claude:c:"), "expected fallback content id, got {old_id}");

        // Next Claude read backfills `canonical_keys` from `records` (without re-reading unchanged transcript).
        crate::claude_usage::read_events(&files, &claude_db, None, 0.0, f64::INFINITY, None).unwrap();
        assert!(claude_index_has_complete_keys(&claude_db));

        // Next sync detects complete keys, upgrades all rows to `claude:k:`, and retires `claude:c:` with ZERO duplicates.
        sync_and_archive(&state, &cache, now + 10.0, true).unwrap();
        let after = query(&state, &HistoryQuery::default());
        assert_eq!(after.get("total").and_then(Json::integer), Some(1));
        let new_id = after.get("items").and_then(Json::as_array).unwrap()[0]
            .as_object()
            .unwrap()
            .get("id")
            .and_then(Json::as_str)
            .unwrap()
            .to_string();
        assert!(new_id.starts_with("claude:k:"), "expected unified stable key id, got {new_id}");

        // Even resetting watermarks to 0 and syncing again yields exact same 1 row!
        let db = open_rw(&state).unwrap();
        db.run("DELETE FROM meta WHERE key LIKE 'wm:%'", &[]).unwrap();
        drop(db);
        sync_and_archive(&state, &cache, now + 20.0, true).unwrap();
        let rerun = query(&state, &HistoryQuery::default());
        assert_eq!(rerun.get("total").and_then(Json::integer), Some(1));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn idle_resync_does_not_rewrite_magpie_project_or_microsecond_watermarks() {
        let root = temp_dir("hist-9");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let now = 1_760_000_000.0;
        // Timestamp with microseconds that would round down at 3 decimals (.9114 -> .911).
        let ts = now - 30.0 + 0.9114;

        let magpie_db =
            cache.join(format!("harness-v{}-magpie-abcdef123456.sqlite3", harness::index_version("magpie")));
        let mdb = Database::open(&magpie_db, 5.0, Mode::ReadWrite).unwrap();
        mdb.execute("CREATE TABLE events(id TEXT, file TEXT, ts REAL, data TEXT)").unwrap();
        let me = object! {
            "id" => "m1", "timestamp" => ts, "agent" => "Claude Code", "model" => "claude-sonnet-4-5-20250929",
            "provider" => "Anthropic", "input" => 1000, "output" => 250, "cached" => 50000, "writes" => 0,
            "cost" => 0.02, "ms" => 4000.0, "ttftMs" => 1000.0, "status" => 200,
        };
        mdb.run(
            "INSERT INTO events VALUES ('m1','f1',?,?)",
            &[Value::Real(ts), Value::Text(Json::Object(me).to_string())],
        )
        .unwrap();
        drop(mdb);

        let claude_db = cache.join("claude-app-usage-v6-abcdef123456.sqlite3");
        let cdb = Database::open(&claude_db, 5.0, Mode::ReadWrite).unwrap();
        cdb.execute(
            "CREATE TABLE canonical(id INTEGER PRIMARY KEY,ts REAL,model TEXT,i INTEGER,o INTEGER,w5 INTEGER,w1 INTEGER,r INTEGER,cost REAL,speed TEXT,geo TEXT,tier TEXT,session BLOB,project TEXT);",
        )
        .unwrap();
        cdb.run(
            "INSERT INTO canonical VALUES (0,?,'claude-sonnet-4-5-20250929',1000,250,0,0,50000,0.02,'standard','global','standard',X'01','my-proj')",
            &[Value::Real(ts + 0.5)],
        )
        .unwrap();
        drop(cdb);

        sync_and_archive(&state, &cache, now, true).unwrap();
        let db = open_ro(&state).unwrap();
        let first_sync = meta_f64(&db, "last_sync_at").unwrap();
        drop(db);

        // Second sync 10 seconds later with NO new requests: `last_sync_at` must NOT be rewritten, and project stays intact!
        sync_and_archive(&state, &cache, now + 10.0, false).unwrap();
        let db = open_ro(&state).unwrap();
        let second_sync = meta_f64(&db, "last_sync_at").unwrap();
        drop(db);
        assert!(
            (second_sync - first_sync).abs() < 1e-9,
            "idle sync should not rewrite DB: {first_sync} vs {second_sync}"
        );

        let all = query(&state, &HistoryQuery::default());
        assert_eq!(all.get("total").and_then(Json::integer), Some(1));
        assert_eq!(
            all.get("items").and_then(Json::as_array).unwrap()[0]
                .as_object()
                .unwrap()
                .get("project")
                .and_then(Json::as_str),
            Some("my-proj")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn retire_legacy_keys_runs_in_linear_time_once_and_skips_steady_syncs() {
        let root = temp_dir("hist-11");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();

        let db = open_rw(&state).unwrap();
        let now = 1_760_000_000.0;
        let pair_count = 5_000usize;
        let orphan_count = 20usize;
        transaction(&db, || {
            for i in 0..pair_count {
                let table = if i < 4_000 { "requests" } else { "archived_requests" };
                let ts = if i < 4_000 { now - (i as f64) * 5.0 } else { now - 40.0 * 86_400.0 - (i as f64) * 5.0 };
                let legacy_id = format!("claude:c:legacy{i:08x}");
                let keyed_id = format!("claude:k:keyed{i:08x}");
                for id in [legacy_id, keyed_id] {
                    db.run(
                        &format!(
                            "INSERT INTO {table}(id,ts,source,agent,model,input,output,cached,writes) VALUES (?,?,?,?,?,?,?,?,?)"
                        ),
                        &[
                            Value::Text(id),
                            Value::Real(ts),
                            Value::Text("claude".into()),
                            Value::Text("Claude".into()),
                            Value::Text("claude-sonnet-4-5-20250929".into()),
                            Value::Integer(100 + i as i64),
                            Value::Integer(50),
                            Value::Integer(0),
                            Value::Integer(0),
                        ],
                    )?;
                }
            }
            for i in 0..orphan_count {
                db.run(
                    "INSERT INTO archived_requests(id,ts,source,agent,model,input,output,cached,writes) VALUES (?,?,?,?,?,?,?,?,?)",
                    &[
                        Value::Text(format!("claude:c:orphan{i:08x}")),
                        Value::Real(now - 90.0 * 86_400.0 - (i as f64)),
                        Value::Text("claude".into()),
                        Value::Text("Claude".into()),
                        Value::Text("claude-sonnet-4-5-20250929".into()),
                        Value::Integer(999 + i as i64),
                        Value::Integer(77),
                        Value::Integer(0),
                        Value::Integer(0),
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap();

        let started = std::time::Instant::now();
        let retired = transaction(&db, || retire_legacy_keys(&db)).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(retired, pair_count as u64);
        assert!(elapsed.as_secs_f64() < 3.0, "retire_legacy_keys took too long: {elapsed:?}");

        // All keyed rows + all orphaned legacy rows remain intact.
        let hot = count_where(&db, "requests", "1=1");
        let arch = count_where(&db, "archived_requests", "1=1");
        assert_eq!(hot, 4_000);
        assert_eq!(arch, 1_000 + orphan_count);
        drop(db);

        // Steady-state sync marks `legacy_keys_retired_v1 = 1` once, then skips retirement on subsequent syncs even
        // when orphaned legacy rows remain.
        sync_and_archive(&state, &cache, now, true).unwrap();
        let db = open_ro(&state).unwrap();
        let first_sync = meta_f64(&db, "last_sync_at").unwrap();
        drop(db);

        sync_and_archive(&state, &cache, now + 10.0, false).unwrap();
        let db = open_ro(&state).unwrap();
        let second_sync = meta_f64(&db, "last_sync_at").unwrap();
        drop(db);
        assert!((second_sync - first_sync).abs() < 1e-9, "steady sync rewrote DB unexpectedly");

        let _ = std::fs::remove_dir_all(&root);
    }
}
