//! Client for self-hosted Starmeter Hub (`crates/hub`): pushes periodic heartbeats, sanitized multi-range usage
//! snapshots, and redacted API remaining balances / subscription limits, and optionally pulls other computers'
//! (including headless Linux servers') usage payloads into `<cache_dir>/hub-devices/` for seamless local merging
//! and per-machine inspection.
//!
//! Credentials live solely in `<state_dir>/keys/hub.json` (0700/0600), never in `preferences.json`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::files;
use crate::http::{self, Request};
use crate::json::{Json, Object};
use crate::object;
use crate::runtime::{Runtime, now};

const SYNC_INTERVAL_SECS: f64 = 60.0;
/// A sync is due a little before the full interval: the loops check every 60 s, and the last sync's time is taken
/// after the ranges were read, so without this every other check was a few seconds short and uploads went every 120 s
/// (UX-4).
const SYNC_SLACK_SECS: f64 = 10.0;
const PRIMARY_LEASE_TTL_SECS: f64 = 90.0;
const HTTP_TIMEOUT_SECS: f64 = 8.0;
const MAX_RESPONSE_BYTES: usize = 8 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubConfig {
    pub url: String,
    pub token: String,
    pub pull: bool,
    pub live: bool,
}

impl HubConfig {
    pub fn base_url(&self) -> String {
        // An address copied from the board's address bar carries #view=…, #device=… or a ?…: the Hub is the part before.
        // It was sent on as it was, and the Hub's answer said to update the Hub (UX-21).
        let url = self.url.trim();
        url.split(['#', '?']).next().unwrap_or(url).trim_end_matches('/').to_string()
    }

    pub fn display_url(&self) -> String {
        let trimmed = self.base_url();
        trimmed.strip_prefix("https://").or_else(|| trimmed.strip_prefix("http://")).unwrap_or(&trimmed).to_string()
    }
}

pub fn config_path(state_dir: &Path) -> PathBuf {
    state_dir.join("keys").join("hub.json")
}

pub fn cache_dir(cache_root: &Path) -> PathBuf {
    cache_root.join("hub-devices")
}

pub fn state_cache_path(cache_root: &Path) -> PathBuf {
    cache_root.join("hub-sync.json")
}

/// How the last heartbeat went, in a file of its own: the sync keeps its state in memory while it runs and would write
/// over a heartbeat noted meanwhile.
fn beat_path(cache_root: &Path) -> PathBuf {
    cache_root.join("hub-beat.json")
}

/// Notes a heartbeat's outcome. A failed one was only printed (or dropped, on the desktop), and since usage goes up
/// only after a good heartbeat the sync's state kept saying when it last went through: a Key changed on the Hub, or a
/// Hub gone, read as 已连接 for as long (UX-3).
pub fn record_beat(cache_root: &Path, outcome: Result<(), &str>) {
    let mut state = std::fs::read(beat_path(cache_root))
        .ok()
        .and_then(|data| Json::parse(&data).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let at = now();
    match outcome {
        Ok(()) => {
            state.insert("lastBeatAt", at);
            state.remove("beatError");
        }
        Err(err) => {
            state.insert("beatError", err);
            state.insert("beatErrorAt", at);
        }
    }
    let _ = files::make_directory(cache_root, 0o700);
    let _ = files::replace_atomically(
        &beat_path(cache_root),
        Json::Object(state).serialized().as_bytes(),
        ".hub-beat-",
        || Ok(()),
    );
}

/// The last heartbeat's outcome: when it went through, and the error of one that failed since.
pub fn beat_state(cache_root: &Path) -> (Option<f64>, Option<String>) {
    let state = std::fs::read(beat_path(cache_root))
        .ok()
        .and_then(|data| Json::parse(&data).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let ok_at = state.get("lastBeatAt").and_then(Json::number);
    let failed = state
        .get("beatError")
        .and_then(Json::as_str)
        .filter(|_| state.get("beatErrorAt").and_then(Json::number).unwrap_or(0.0) >= ok_at.unwrap_or(0.0))
        .map(str::to_string);
    (ok_at, failed)
}

/// What is wrong with the Hub now: a heartbeat that failed since the last good one, else the last sync's error.
pub fn hub_error(cache_root: &Path) -> Option<String> {
    beat_state(cache_root)
        .1
        .or_else(|| load_sync_state(cache_root).get("lastError").and_then(Json::as_str).map(str::to_string))
}

pub fn primary_lease_path(state_dir: &Path) -> PathBuf {
    state_dir.join("hub-primary-lease.json")
}

/// Records that a live-capable primary reporter (standalone desktop app or `starmeter agent`) is actively reporting
/// for this Hub in the shared `state_dir`, so a co-installed SwiftBar plugin skips duplicate non-live heartbeats.
pub fn touch_primary_lease(state_dir: &Path, cfg: &HubConfig, moment: f64) {
    let _ = files::make_directory(state_dir, 0o700);
    let payload = object! {
        "schema" => 1,
        "at" => moment,
        "pid" => std::process::id() as i64,
        "url" => cfg.base_url(),
    };
    let _ = files::replace_atomically(
        &primary_lease_path(state_dir),
        Json::Object(payload).serialized().as_bytes(),
        ".hub-lease-",
        || Ok(()),
    );
}

/// Releases the primary reporter lease when this process exits cleanly, without removing another process's lease.
pub fn release_primary_lease(state_dir: &Path) {
    let path = primary_lease_path(state_dir);
    let mine = std::process::id() as i64;
    let should_remove = std::fs::read(&path)
        .ok()
        .and_then(|d| Json::parse(&d).ok())
        .and_then(|v| v.as_object().cloned())
        .and_then(|obj| obj.get("pid").and_then(Json::integer))
        .is_none_or(|pid| pid == mine);
    if should_remove {
        let _ = std::fs::remove_file(&path);
    }
}

/// Returns true while a primary reporter (standalone app / CLI agent) holds a fresh lease for the configured Hub.
pub fn primary_lease_active(state_dir: &Path, moment: f64) -> bool {
    let Some(cfg) = load_config(state_dir) else {
        return false;
    };
    let Some(obj) = std::fs::read(primary_lease_path(state_dir))
        .ok()
        .and_then(|d| Json::parse(&d).ok())
        .and_then(|v| v.as_object().cloned())
    else {
        return false;
    };
    let Some(url) = obj.get("url").and_then(Json::as_str) else {
        return false;
    };
    if url != cfg.base_url() {
        return false;
    }
    let Some(at) = obj.get("at").and_then(Json::number) else {
        return false;
    };
    at.is_finite() && moment - at >= -5.0 && moment - at < PRIMARY_LEASE_TTL_SECS
}

/// The process holding the primary reporter lease now, when one does and it is running and isn't this one: another
/// reporter of this device on this computer (the app, or another agent).
pub fn lease_holder(state_dir: &Path, moment: f64) -> Option<u32> {
    if !primary_lease_active(state_dir, moment) {
        return None;
    }
    let pid = std::fs::read(primary_lease_path(state_dir))
        .ok()
        .and_then(|d| Json::parse(&d).ok())
        .and_then(|v| v.get("pid").and_then(Json::integer))
        .and_then(|pid| u32::try_from(pid).ok())?;
    (pid != std::process::id() && crate::platform::alive(pid)).then_some(pid)
}

/// Clears cached Hub sync timestamps/revisions so the next connect or update immediately publishes cached usage.
pub fn clear_sync_state(cache_root: &Path) {
    let _ = std::fs::remove_file(state_cache_path(cache_root));
}

pub fn load_config(state_dir: &Path) -> Option<HubConfig> {
    let data = std::fs::read(config_path(state_dir)).ok()?;
    let obj = Json::parse(&data).ok()?.as_object()?.clone();
    let url = obj.get("url").and_then(Json::as_str)?.trim().to_string();
    let token = obj.get("token").and_then(Json::as_str)?.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) || token.is_empty() {
        return None;
    }
    let pull = obj.get("pull").and_then(Json::as_bool).unwrap_or(true);
    Some(HubConfig { url, token, pull, live: obj.get("live").and_then(Json::as_bool).unwrap_or(true) })
}

pub fn save_config(state_dir: &Path, cfg: &HubConfig) -> Result<(), String> {
    let url = cfg.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Hub 地址需要以 http:// 或 https:// 开头".into());
    }
    if cfg.token.trim().is_empty() {
        return Err("Agent Token 不能为空".into());
    }
    let keys_dir = state_dir.join("keys");
    files::make_directory(&keys_dir, 0o700).map_err(|e| e.to_string())?;
    let payload = object! {
        "schema" => 1,
        "url" => url.trim_end_matches('/'),
        "token" => cfg.token.trim(),
        "pull" => cfg.pull,
        "live" => cfg.live,
    };
    files::replace_atomically(
        &config_path(state_dir),
        Json::Object(payload).serialized().as_bytes(),
        ".hub-",
        || Ok(()),
    )
    .map_err(|e| e.to_string())
}

pub fn clear_config(state_dir: &Path, cache_root: &Path) {
    let _ = std::fs::remove_file(config_path(state_dir));
    let _ = std::fs::remove_file(primary_lease_path(state_dir));
    let _ = std::fs::remove_dir_all(cache_dir(cache_root));
    let _ = std::fs::remove_file(state_cache_path(cache_root));
    let _ = std::fs::remove_file(cache_root.join("hub-pacing.json"));
    let _ = std::fs::remove_file(beat_path(cache_root));
}

pub fn load_sync_state(cache_root: &Path) -> Object {
    std::fs::read(state_cache_path(cache_root))
        .ok()
        .and_then(|d| Json::parse(&d).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Returns true if a Hub sync is due right now (avoids building the 8-range payload when throttled, `DAV-4`).
pub fn is_due(cache_root: &Path, force: bool) -> bool {
    if force {
        return true;
    }
    let sync_state = load_sync_state(cache_root);
    let current_now = now();
    !matches!(
        sync_state.get("lastSyncAt").and_then(Json::number),
        Some(last) if current_now - last >= 0.0 && current_now - last < SYNC_INTERVAL_SECS - SYNC_SLACK_SECS
    )
}

fn save_sync_state(cache_root: &Path, state: &Object) {
    let _ = files::make_directory(cache_root, 0o700);
    let _ = files::replace_atomically(
        &state_cache_path(cache_root),
        Json::Object(state.clone()).serialized().as_bytes(),
        ".hub-state-",
        || Ok(()),
    );
}

fn send_hub(cfg: &HubConfig, method: &str, path: &str, body: Option<Vec<u8>>) -> Result<http::Response, String> {
    send_hub_with(cfg, method, path, body, None)
}

/// send_hub with the tag of what was read last, so an answer that hasn't changed comes back empty (304).
fn send_hub_with(
    cfg: &HubConfig,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
    if_none_match: Option<&str>,
) -> Result<http::Response, String> {
    let url = format!("{}{path}", cfg.base_url());
    let direct = crate::host::local_address(&url);
    let mut headers = vec![
        ("Authorization", format!("Bearer {}", cfg.token)),
        ("User-Agent", format!("Starmeter/{}", crate::VERSION)),
    ];
    if body.is_some() {
        headers.push(("Content-Type", "application/json; charset=utf-8".into()));
    }
    if let Some(tag) = if_none_match {
        headers.push(("If-None-Match", tag.to_string()));
    }
    http::send_explained(
        &url,
        Request {
            method,
            headers,
            body,
            timeout: HTTP_TIMEOUT_SECS,
            follow_redirects: false,
            direct,
            limit: MAX_RESPONSE_BYTES,
        },
    )
    .map_err(|e| e.to_string())
}

pub fn test_connection(cfg: &HubConfig) -> Result<(), String> {
    // Strictly test an endpoint gated by agent_token so wrong or read-only tokens are always rejected (HUB-5).
    let resp = send_hub(cfg, "POST", "/api/v1/auth/check", Some(b"{}".to_vec()))?;
    if resp.status == 200 {
        return Ok(());
    }
    match resp.status {
        // The names the panel uses: a board Key, or a Key changed on the Hub, is turned away just the same (UX-21).
        401 | 403 => Err("上报 Key 不对（HTTP 401）：要填 Hub 的上报 Key，不是看板 Key".into()),
        404 => Err("这个地址上没有找到 Hub（HTTP 404）：填 Hub 的网址本身；Hub 太旧时先更新它".into()),
        code => Err(format!("连接 Hub 失败（HTTP {code}）")),
    }
}

/// Extracts redacted API remaining balance / spend readings and subscription progress from already-built panel
/// entries (ZERO keys, ZERO raw credentials, ZERO nested `render()` calls; `WID-1`, `WID-4`).
pub fn extract_balances_and_subscriptions(entries: &[Json]) -> (Vec<Json>, Vec<Json>) {
    extract_services(entries, false)
}

/// Extracts redacted API readings (including configured key-check APIs and per-key read-only details) and
/// subscriptions (including window gauges and read-only reset/pace/reserve details) for Starmeter Hub.
pub fn extract_hub_balances_and_subscriptions(entries: &[Json]) -> (Vec<Json>, Vec<Json>) {
    extract_services(entries, true)
}

fn looks_like_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("sk-")
        || lower.contains("xai-")
        || lower.contains("aiza")
        || lower.contains("ghp_")
        || lower.contains("bearer ")
}

fn looks_like_local_path(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.contains("/Library/")
        || trimmed.contains("\\AppData\\")
        || trimmed.ends_with(".key")
        || trimmed.ends_with(".json")
        || trimmed.starts_with("环境变量 ")
}

fn redact_email_tokens(text: &str) -> Option<String> {
    if looks_like_secret(text) {
        return None;
    }
    if !text.contains('@') {
        return Some(text.to_string());
    }
    // Strip email-like segments while keeping surrounding labels/percentages when safe.
    let kept: Vec<&str> =
        text.split(" · ").map(str::trim).filter(|part| !part.is_empty() && !part.contains('@')).collect();
    if kept.is_empty() { None } else { Some(kept.join(" · ")) }
}

fn sanitize_gauges(raw: &[Json]) -> Vec<Json> {
    let mut out = Vec::new();
    for g in raw.iter().take(8) {
        let Some(obj) = g.as_object() else { continue };
        let Some(label) = obj.get("label").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(used) = obj.get("used").and_then(Json::number).filter(|v| v.is_finite()) else {
            continue;
        };
        let level = obj.get("level").and_then(Json::as_str).unwrap_or("normal");
        let place = obj.get("place").and_then(Json::integer).unwrap_or(out.len() as i64);
        let mut item = object! {
            "label" => label,
            "used" => used.clamp(0.0, 100.0),
            "level" => level,
            "place" => place,
        };
        if let Some(group) = obj.get("group").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            item.insert("group", group);
        }
        out.push(Json::Object(item));
    }
    out
}

fn sanitize_detail_rows(children: &[Json], depth: usize) -> Vec<Json> {
    if depth >= 2 {
        return Vec::new();
    }
    let limit = if depth == 0 { 24 } else { 12 };
    let mut out = Vec::new();
    for child in children {
        if out.len() >= limit {
            break;
        }
        let Some(obj) = child.as_object() else { continue };
        if obj.get("separator").is_some_and(Json::is_truthy) {
            continue;
        }
        let raw_label = obj.get("label").and_then(Json::as_str).unwrap_or("").trim();
        if raw_label.is_empty() {
            continue;
        }
        let raw_value = obj.get("value").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
        let raw_detail = obj.get("detail").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
        let has_action = obj.get("action").is_some_and(Json::is_truthy);
        let has_href = obj.get("href").is_some_and(Json::is_truthy);
        let verbatim = obj.get("verbatim").is_some_and(Json::is_truthy);
        if verbatim {
            continue;
        }
        if has_href {
            continue;
        }
        if has_action {
            // Preserve read-only status from "测试 Key" ("有效 · 12:00") and freshness labels, strip all interactive rows.
            if raw_label == "测试 Key"
                && let Some(val) = raw_value.filter(|v| *v != "未测试")
                && let Some(safe_val) = redact_email_tokens(val)
            {
                out.push(object! { "label" => "Key 状态", "value" => safe_val }.into());
            } else if (raw_label.starts_with("更新于")
                || raw_label.starts_with("上次更新")
                || raw_label.starts_with("刚刚更新"))
                && let Some(safe_label) = redact_email_tokens(raw_label)
            {
                let mut row = object! { "label" => safe_label };
                if let Some(val) = raw_value.and_then(redact_email_tokens) {
                    row.insert("value", val);
                }
                out.push(Json::Object(row));
            }
            continue;
        }
        if raw_label == "来源" && raw_detail.is_some_and(looks_like_local_path) {
            continue;
        }
        if looks_like_secret(raw_label)
            || raw_value.is_some_and(looks_like_secret)
            || raw_detail.is_some_and(looks_like_secret)
        {
            continue;
        }
        let Some(label) = redact_email_tokens(raw_label) else {
            continue;
        };
        let value = raw_value.and_then(redact_email_tokens);
        let detail = raw_detail.filter(|d| !looks_like_local_path(d)).and_then(redact_email_tokens);
        let sub_children = obj
            .get("children")
            .and_then(Json::as_array)
            .map(|arr| sanitize_detail_rows(arr, depth + 1))
            .unwrap_or_default();
        let mut row = object! { "label" => label };
        if let Some(v) = value {
            row.insert("value", v);
        }
        if let Some(d) = detail {
            row.insert("detail", d);
        }
        if let Some(level) = obj.get("usageLevel").and_then(Json::as_str).filter(|l| *l != "normal") {
            row.insert("usageLevel", level);
        }
        if let Some(light) = obj.get("statusLight").and_then(Json::as_str) {
            row.insert("statusLight", light);
        }
        if !sub_children.is_empty() {
            row.insert("children", Json::Array(sub_children));
        }
        out.push(Json::Object(row));
    }
    out
}

fn extract_services(entries: &[Json], include_configured_apis: bool) -> (Vec<Json>, Vec<Json>) {
    let mut balances = Vec::new();
    let mut subscriptions = Vec::new();

    for entry in entries {
        let Some(obj) = entry.as_object() else { continue };
        let module = obj.get("module").and_then(Json::as_str).unwrap_or("");
        if module.is_empty() {
            continue;
        }
        let Some(service) = crate::catalog::SERVICES.iter().find(|s| s.key == module) else {
            continue;
        };
        let label = obj.get("label").and_then(Json::as_str).unwrap_or(module);
        let value = obj.get("value").and_then(Json::as_str).unwrap_or("").trim();
        let level = obj.get("usageLevel").and_then(Json::as_str).unwrap_or("normal");
        let share = obj.get("share").and_then(Json::number);
        let share_level = obj.get("shareLevel").and_then(Json::as_str);
        let detail = obj
            .get("detail")
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !looks_like_local_path(s))
            .and_then(redact_email_tokens);
        let details =
            obj.get("children").and_then(Json::as_array).map(|arr| sanitize_detail_rows(arr, 0)).unwrap_or_default();

        if value.is_empty() || matches!(value, "未配置" | "待同步") {
            continue;
        }
        if service.category == "API" {
            let is_balance_or_spend = value.starts_with("余额") || value.starts_with("本月已用");
            let allowed = is_balance_or_spend || (include_configured_apis && !matches!(value, "已标记"));
            if !allowed {
                continue;
            }
            let Some(safe_value) = redact_email_tokens(value) else {
                continue;
            };
            let mut item = object! {
                "id" => module,
                "label" => label,
                "value" => safe_value,
                "level" => level,
            };
            if let Some(d) = detail {
                item.insert("detail", d);
            }
            if !details.is_empty() {
                item.insert("details", Json::Array(details));
            }
            balances.push(Json::Object(item));
        } else if service.category == "订阅" {
            if matches!(value, "无花费权限" | "打开 Antigravity 后显示" | "未发现 Antigravity" | "已标记")
            {
                continue;
            }
            let pct = share.map(|s| (s * 100.0).clamp(0.0, 100.0)).or_else(|| parse_percent(value));
            // Privacy redaction (`DEV-6`): multi-account OpenCodex rows may contain account names or email
            // addresses ("已用 alice@example.com 76% · bob 20%"). Keep only the numeric percentage.
            let safe_value = if value.contains('@')
                || (value.starts_with("已用 ") && value.contains(" · ") && !value.contains("截至"))
            {
                pct.map(|p| format!("已用 {}%", p.round() as i64)).unwrap_or_else(|| value.to_string())
            } else {
                value.to_string()
            };
            let mut item = object! {
                "id" => module,
                "label" => label,
                "value" => safe_value,
                "level" => level,
            };
            if let Some(p) = pct {
                item.insert("percent", p);
            }
            if let Some(sl) = share_level {
                item.insert("shareLevel", sl);
            }
            if let Some(d) = detail {
                item.insert("detail", d);
            }
            if let Some(raw_gauges) = obj.get("gauges").and_then(Json::as_array) {
                let gauges = sanitize_gauges(raw_gauges);
                if !gauges.is_empty() {
                    item.insert("gauges", Json::Array(gauges));
                }
            }
            if !details.is_empty() {
                item.insert("details", Json::Array(details));
            }
            subscriptions.push(Json::Object(item));
        }
    }
    (balances, subscriptions)
}

/// Convenience wrapper for background Hub uploads outside `panel_snapshot`.
pub fn collect_balances_and_subscriptions(runtime: &Runtime) -> (Vec<Json>, Vec<Json>) {
    let entries = runtime.render(|| runtime.resource_panel_entries(&runtime.cached_data()));
    extract_hub_balances_and_subscriptions(&entries)
}

fn parse_percent(text: &str) -> Option<f64> {
    let pct_pos = text.find('%')?;
    let before = &text[..pct_pos];
    let digits: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    digits.parse::<f64>().ok()
}

fn service_readings(runtime: &Runtime) -> Object {
    let (balances, subscriptions) = collect_balances_and_subscriptions(runtime);
    let mut readings = Object::new();
    if !balances.is_empty() {
        readings.insert("balances", Json::Array(balances));
    }
    if !subscriptions.is_empty() {
        readings.insert("subscriptions", Json::Array(subscriptions));
    }
    readings
}

/// Uploads this machine's usage snapshot (plus redacted API balances & subscriptions) to Hub and pulls other nodes'
/// payloads into `<cache_dir>/hub-devices/`. Serialized with `clear-hub` via `hub-sync.lock` (`DEV-6`).
pub fn sync_now(runtime: &Runtime, payload_obj: &Object, force: bool) -> Result<usize, String> {
    sync_with_readings(runtime, payload_obj, service_readings(runtime), force)
}

fn sync_with_readings(runtime: &Runtime, payload_obj: &Object, readings: Object, force: bool) -> Result<usize, String> {
    let state_dir = Path::new(&runtime.state_dir);
    let cache_root = Path::new(&runtime.cache_dir);
    let Some(res) = runtime.with_lock("hub-sync.lock", force, || {
        let Some(cfg) = load_config(state_dir) else { return Ok(0) };

        let mut sync_state = load_sync_state(cache_root);
        let current_now = now();
        if !force
            && let Some(last) = sync_state.get("lastSyncAt").and_then(Json::number)
            && current_now - last >= 0.0
            && current_now - last < SYNC_INTERVAL_SECS - SYNC_SLACK_SECS
        {
            return Ok(sync_state.get("remoteCount").and_then(Json::integer).unwrap_or(0).max(0) as usize);
        }

        let result = (|| -> Result<usize, String> {
            let mut envelope = readings;
            envelope.insert("os", std::env::consts::OS);
            envelope.insert("arch", std::env::consts::ARCH);
            envelope.insert("payload", Json::Object(payload_obj.clone()));
            let digest = usage_digest(payload_obj, &envelope);
            // A failed upload must still advertise the revision we actually measured for the next retry.
            sync_state.insert("observedRev", digest.as_str());
            let last_upload = sync_state.get("lastUploadAt").and_then(Json::number).unwrap_or(0.0);
            if force
                || sync_state.get("usageRev").and_then(Json::as_str) != Some(&digest)
                || !(0.0..1800.0).contains(&(current_now - last_upload))
            {
                envelope.insert("usageRev", digest.as_str());
                let resp =
                    send_hub(&cfg, "POST", "/api/v1/usage", Some(Json::Object(envelope).serialized().into_bytes()))?;
                if resp.status != 200 {
                    return Err(format!("上传用量到 Hub 失败（HTTP {}）", resp.status));
                }
                sync_state.insert("lastUploadAt", current_now);
                sync_state.insert("usageRev", digest);
            }
            let mut count = 0usize;
            if cfg.pull {
                let my_id = runtime.device_id();
                // Read again only when another computer uploaded since: the Hub answers 304 to the tag of what was
                // read last and the copies here stay as they are, instead of every computer's whole history being
                // downloaded and rewritten each minute (UX-6).
                let known = sync_state.get("pullTag").and_then(Json::as_str).map(str::to_string);
                let path = format!("/api/v1/devices?exclude={my_id}");
                let pull_resp = send_hub_with(&cfg, "GET", &path, None, known.as_deref())?;
                if pull_resp.status == 304 && known.is_some() {
                    count = std::fs::read_dir(cache_dir(cache_root))
                        .map(|entries| {
                            entries
                                .flatten()
                                .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
                                .count()
                        })
                        .unwrap_or(0);
                } else if pull_resp.status == 200
                    && let Ok(Json::Object(obj)) = Json::parse(&pull_resp.body)
                    && let Some(arr) = obj.get("devices").and_then(Json::as_array)
                {
                    match pull_resp.header("ETag") {
                        Some(tag) => sync_state.insert("pullTag", tag),
                        None => {
                            sync_state.remove("pullTag");
                        }
                    }
                    let mirror = cache_dir(cache_root);
                    let _ = files::make_directory(&mirror, 0o700);
                    let mut active_files = HashSet::new();
                    for item in arr {
                        let Some(dev) = item.as_object() else { continue };
                        let Some(id) = dev.get("device").and_then(Json::as_str) else { continue };
                        if id == my_id || !crate::devices::is_safe_device_id(id) {
                            continue;
                        }
                        let fname = format!("{id}.json");
                        let target = mirror.join(&fname);
                        if target.parent() != Some(mirror.as_path()) {
                            continue;
                        }
                        active_files.insert(fname);
                        let bytes = Json::Object(dev.clone()).serialized().into_bytes();
                        let _ = files::replace_atomically(&target, &bytes, ".hub-", || Ok(()));
                        count += 1;
                    }
                    if let Ok(entries) = std::fs::read_dir(&mirror) {
                        for entry in entries.flatten() {
                            let name = entry.file_name().to_string_lossy().into_owned();
                            if name.ends_with(".json") && !active_files.contains(&name) {
                                let _ = std::fs::remove_file(entry.path());
                            }
                        }
                    }
                }
            }
            sync_state.insert("remoteCount", count as i64);
            Ok(count)
        })();

        sync_state.insert("lastSyncAt", current_now);
        match &result {
            Ok(_) => {
                sync_state.insert("lastOkAt", current_now);
                sync_state.insert("lastError", Json::Null);
            }
            Err(err) => {
                sync_state.insert("lastError", err.as_str());
            }
        }
        save_sync_state(cache_root, &sync_state);
        result
    }) else {
        return Ok(0);
    };
    res
}

pub fn delete_remote_device(state_dir: &Path, device_id: &str) -> Result<(), String> {
    let Some(cfg) = load_config(state_dir) else { return Ok(()) };
    delete_device_on(&cfg, device_id)
}

/// Removes a device's record from a given Hub (the one being left for another, UX-10).
pub fn delete_device_on(cfg: &HubConfig, device_id: &str) -> Result<(), String> {
    let resp = send_hub(cfg, "DELETE", &format!("/api/v1/devices/{device_id}"), None)?;
    if matches!(resp.status, 200 | 204 | 404) {
        Ok(())
    } else {
        Err(format!("从 Hub 删除本机记录失败（HTTP {}）", resp.status))
    }
}

// Include the redacted service readings too: they may change while token totals stay still.
fn usage_digest(payload: &Object, envelope: &Object) -> String {
    let nums = object! {
        "usage" => crate::webdav::stable_payload_digest(Json::Object(payload.clone()).serialized().as_bytes()),
        "balances" => envelope.get("balances").cloned(),
        "subscriptions" => envelope.get("subscriptions").cloned(),
    };
    crate::py::sha256_hex(Json::Object(nums).serialized().as_bytes())
}

pub(crate) fn heartbeat(cfg: &HubConfig, body: Object) -> Result<Object, String> {
    let resp = send_hub(cfg, "POST", "/api/v1/heartbeat", Some(Json::Object(body).serialized().into_bytes()))?;
    if resp.status != 200 {
        return Err(format!("心跳上报失败（HTTP {}）", resp.status));
    }
    Json::parse(&resp.body)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .ok_or_else(|| "Invalid Hub heartbeat reply".into())
}

/// Prepare other ranges only when a changed cached payload, a requested refresh, or a keepalive warrants uploading.
/// On initial connect/reconnect (or when forced with newer cached data), uploads the already-cached ranges immediately
/// before refreshing stale historical ranges so the Hub homepage shows the device and its figures right away.
pub fn sync_report(runtime: &Runtime, force: bool) -> Result<usize, String> {
    let cache = Path::new(&runtime.cache_dir);
    if !force && !is_due(cache, false) {
        return Ok(0);
    }
    let state = load_sync_state(cache);
    let mut payload = runtime.build_device_payload();
    let readings = service_readings(runtime);
    let digest = usage_digest(&payload, &readings);
    let never_uploaded = state.get("lastUploadAt").and_then(Json::number).is_none();
    let has_ranges = payload.get("ranges").and_then(Json::as_object).is_some_and(|r| !r.is_empty());
    let mut fast_uploaded: Option<(String, usize)> = None;
    if has_ranges
        && (never_uploaded || (force && state.get("usageRev").and_then(Json::as_str) != Some(digest.as_str())))
    {
        let count = sync_with_readings(runtime, &payload, readings.clone(), true)?;
        fast_uploaded = Some((digest.clone(), count));
    }
    let age = now() - state.get("lastUploadAt").and_then(Json::number).unwrap_or(0.0);
    if force
        || never_uploaded
        || state.get("usageRev").and_then(Json::as_str) != Some(&digest)
        || !(0.0..1800.0).contains(&age)
    {
        for (range, _) in crate::runtime::RANGES {
            runtime.with_lock("range-refresh.lock", true, || runtime.range_usage(Some(range), Some(60.0)));
        }
        payload = runtime.build_device_payload();
    }
    if let Some((prev_digest, count)) = fast_uploaded {
        let fresh_readings = service_readings(runtime);
        let fresh_digest = usage_digest(&payload, &fresh_readings);
        if fresh_digest == prev_digest {
            return Ok(count);
        }
        return sync_with_readings(runtime, &payload, fresh_readings, true);
    }
    sync_with_readings(runtime, &payload, readings, force || never_uploaded)
}

/// Wait for both lanes before removing this device. An older heartbeat must not re-create it after DELETE.
pub fn disconnect(runtime: &Runtime) -> Result<(), String> {
    let state = Path::new(&runtime.state_dir);
    runtime
        .with_lock("hub-beat.lock", true, || {
            runtime
                .with_lock("hub-sync.lock", true, || {
                    let removed = delete_remote_device(state, &runtime.device_id());
                    clear_config(state, Path::new(&runtime.cache_dir));
                    removed
                })
                .ok_or_else(|| String::from("Hub sync lock unavailable"))?
        })
        .ok_or_else(|| String::from("Hub heartbeat lock unavailable"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_heartbeat_is_the_hubs_error_until_one_goes_through() {
        let cache = std::env::temp_dir().join(format!("starmeter-hub-beat-{}", crate::runtime::random_hex(8)));
        std::fs::create_dir_all(&cache).unwrap();
        let mut state = Object::new();
        state.insert("lastOkAt", now());
        save_sync_state(&cache, &state);
        assert_eq!(hub_error(&cache), None, "the last sync went through");
        record_beat(&cache, Err("心跳上报失败（HTTP 401）"));
        assert_eq!(hub_error(&cache).as_deref(), Some("心跳上报失败（HTTP 401）"));
        record_beat(&cache, Ok(()));
        assert_eq!(hub_error(&cache), None);
        assert!(beat_state(&cache).0.is_some());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_sync_a_few_seconds_short_of_a_minute_ago_is_due() {
        let cache = std::env::temp_dir().join(format!("starmeter-hub-due-{}", crate::runtime::random_hex(8)));
        std::fs::create_dir_all(&cache).unwrap();
        assert!(is_due(&cache, false), "never synced");
        let at = |ago: f64| {
            let mut state = Object::new();
            state.insert("lastSyncAt", now() - ago);
            save_sync_state(&cache, &state);
        };
        at(55.0);
        assert!(is_due(&cache, false), "the loop's next check, a few seconds short of a minute");
        at(20.0);
        assert!(!is_due(&cache, false));
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn primary_lease_blocks_swiftbar_while_active_and_releases_cleanly() {
        let base = std::env::temp_dir().join(format!("starmeter-hub-lease-{}", crate::runtime::random_hex(8)));
        let state = base.join("state");
        let cache = base.join("cache");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();

        let cfg =
            HubConfig { url: "https://hub.example.com/".into(), token: "secret-token".into(), pull: true, live: true };
        save_config(&state, &cfg).unwrap();
        assert!(!primary_lease_active(&state, 1_000.0));

        touch_primary_lease(&state, &cfg, 1_000.0);
        assert!(primary_lease_active(&state, 1_000.0));
        assert!(primary_lease_active(&state, 1_089.0));
        assert!(!primary_lease_active(&state, 1_090.0), "lease expires after 90s");

        // Changing the Hub URL invalidates an older lease for a different server.
        let other = HubConfig { url: "https://hub2.example.com".into(), ..cfg.clone() };
        save_config(&state, &other).unwrap();
        assert!(!primary_lease_active(&state, 1_010.0));

        save_config(&state, &cfg).unwrap();
        assert!(primary_lease_active(&state, 1_010.0));
        release_primary_lease(&state);
        assert!(!primary_lease_active(&state, 1_010.0));

        touch_primary_lease(&state, &cfg, 1_000.0);
        clear_config(&state, &cache);
        assert!(!primary_lease_path(&state).exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sync_report_fast_publishes_cached_ranges_on_initial_connect() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut paths = Vec::new();
            let _ = listener.set_nonblocking(false);
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = vec![0u8; 32_768];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let line = req.lines().next().unwrap_or("").to_string();
                let body = if line.starts_with("POST /api/v1/usage") { r#"{"ok":true}"# } else { r#"{"devices":[]}"# };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                paths.push((line, req));
                if !paths.is_empty() && paths[0].0.starts_with("POST /api/v1/usage") {
                    break;
                }
            }
            paths
        });

        let base = std::env::temp_dir().join(format!("starmeter-hub-fast-sync-{}", crate::runtime::random_hex(8)));
        let state = base.join("state");
        let cache = base.join("cache");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();

        let mut prefs = crate::preferences::defaults();
        prefs.insert("visible", Json::from(vec!["summary".to_string(), "claude".to_string()]));
        std::fs::write(state.join("preferences.json"), Json::Object(prefs).serialized()).unwrap();
        let cfg = HubConfig { url: format!("http://{addr}"), token: "test-token".into(), pull: false, live: true };
        save_config(&state, &cfg).unwrap();

        let mut env = std::collections::HashMap::new();
        env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
        env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
        env.insert("CLAUDE_CONFIG_DIR".into(), base.join("empty-claude").to_string_lossy().into_owned());
        let rt = Runtime::new(env, "starmeter");
        let moment = now();
        let zone = rt.local_zone();
        let (start, _) = crate::range_usage::range_bounds("today", moment, &zone);
        let day = crate::tally::local_day(moment, &zone);
        // Pre-populate all ranges as fresh caches so Phase 1 uploads immediately and Phase 2 sees no digest change.
        for (key, _) in crate::runtime::RANGES {
            let payload = object! {
                "range" => key,
                "start" => if key == "all" { Json::Int(0) } else { Json::Double(start) },
                "end" => moment,
                "claude" => object! {
                    "summary" => object! {
                        "totalTokens" => 5000,
                        "outputTokens" => 1000,
                        "requests" => 2,
                        "estimatedCostUsd" => 0.2,
                        "coverageRatio" => 1.0,
                    },
                    "models" => Json::Array(vec![]),
                    "days" => Json::Array(vec![]),
                    "hours" => Json::Array(vec![]),
                },
            };
            let record = object! { "schema" => 1, "fetchedAt" => moment, "day" => day.as_str(), "payload" => payload };
            rt.write_json_cache(&rt.cache_path(&rt.range_cache_name(Some(key))), &Json::Object(record));
        }

        sync_report(&rt, true).expect("initial sync_report succeeds");
        let reqs = server.join().unwrap();
        assert_eq!(reqs.len(), 1, "when cached ranges are already fresh, only one immediate upload is needed");
        assert!(reqs[0].0.starts_with("POST /api/v1/usage"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn hub_service_extraction_preserves_gauges_and_redacts_secrets_paths_and_actions() {
        let entries = vec![
            object! {
                "module" => "claude-subscription",
                "label" => "Claude 订阅",
                "value" => "本周已用 83%",
                "usageLevel" => "warning",
                "share" => 0.83,
                "shareLevel" => "warning",
                "gauges" => Json::Array(vec![
                    object! { "label" => "5 小时", "used" => 18.0, "level" => "normal", "place" => 0 }.into(),
                    object! { "label" => "本周", "used" => 83.0, "level" => "warning", "place" => 1 }.into(),
                ]),
                "children" => Json::Array(vec![
                    object! { "label" => "5 小时", "value" => "已用 18%", "detail" => "重置于 18:00 · 比匀速少用 10%" }.into(),
                    object! { "label" => "订阅月费…", "value" => "$20", "action" => Json::Array(vec!["set-price".into()]) }.into(),
                    object! { "label" => "打开用量页面", "href" => "https://claude.ai" }.into(),
                ]),
            }
            .into(),
            object! {
                "module" => "deepseek",
                "label" => "DeepSeek API",
                "value" => "余额 ¥223.30 (2)",
                "usageLevel" => "normal",
                "children" => Json::Array(vec![
                    object! {
                        "label" => "主账号",
                        "value" => "余额 ¥180.00",
                        "children" => Json::Array(vec![
                            object! { "label" => "来源", "detail" => "/Users/alice/Library/Application Support/SwiftBarToken/keys/deepseek/1.key" }.into(),
                            object! { "label" => "密钥", "value" => "sk-secret123456" }.into(),
                            object! { "label" => "充值余额", "value" => "¥180.00" }.into(),
                        ]),
                    }
                    .into(),
                    object! { "label" => "备用", "value" => "余额 ¥43.30" }.into(),
                    object! { "label" => "添加 Key…", "action" => Json::Array(vec!["add-api-key".into()]) }.into(),
                ]),
            }
            .into(),
            object! {
                "module" => "chatgpt-api",
                "label" => "ChatGPT API",
                "value" => "Key 有效",
                "children" => Json::Array(vec![
                    object! {
                        "label" => "默认",
                        "value" => "Key 有效",
                        "children" => Json::Array(vec![
                            object! { "label" => "测试 Key", "value" => "有效 · 12:00", "action" => Json::Array(vec!["test-api-key".into()]) }.into(),
                        ]),
                    }
                    .into(),
                ]),
            }
            .into(),
        ];

        let (balances, subs) = extract_hub_balances_and_subscriptions(&entries);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].get("gauges").and_then(Json::as_array).map(Vec::len), Some(2));
        let sub_details = subs[0].get("details").and_then(Json::as_array).expect("sub details");
        assert_eq!(sub_details.len(), 1, "action and href rows must be stripped");
        assert_eq!(sub_details[0].get("label").and_then(Json::as_str), Some("5 小时"));

        assert_eq!(balances.len(), 2, "Hub includes both balance APIs and configured key-check APIs");
        let ds_details = balances[0].get("details").and_then(Json::as_array).expect("deepseek key details");
        assert_eq!(ds_details.len(), 2, "only the two named keys remain, add-api-key stripped");
        let primary_children = ds_details[0].get("children").and_then(Json::as_array).expect("primary key sub-rows");
        assert_eq!(primary_children.len(), 1, "local key path and sk- secret must be redacted");
        assert_eq!(primary_children[0].get("label").and_then(Json::as_str), Some("充值余额"));

        let gpt_children = balances[1].get("details").and_then(Json::as_array).unwrap()[0]
            .get("children")
            .and_then(Json::as_array)
            .expect("chatgpt key sub-rows");
        assert_eq!(gpt_children[0].get("label").and_then(Json::as_str), Some("Key 状态"));
        assert_eq!(gpt_children[0].get("value").and_then(Json::as_str), Some("有效 · 12:00"));
    }
}
