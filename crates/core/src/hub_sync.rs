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
/// A heartbeat that asks the Hub to wait (`wait`) may be held up to 20 s for someone to open 实时: it is given that
/// long on top of the usual time.
const HELD_TIMEOUT_SECS: f64 = HTTP_TIMEOUT_SECS + 22.0;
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
/// Hub gone, read as 已连接 for as long (UX-3). The Hub's address goes with it: a heartbeat answered by a Hub left while
/// it was out says nothing of the next one (R17-01).
pub fn record_beat(cache_root: &Path, cfg: &HubConfig, outcome: Result<(), &str>) {
    let url = cfg.base_url();
    let mut state = std::fs::read(beat_path(cache_root))
        .ok()
        .and_then(|data| Json::parse(&data).ok())
        .and_then(|value| value.as_object().cloned())
        .filter(|state| state.get("url").and_then(Json::as_str).is_none_or(|was| was == url))
        .unwrap_or_default();
    state.insert("url", url);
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

/// The last heartbeat's outcome with the Hub configured: when it went through, and the error of one that failed since.
/// One noted for another Hub is not this one's (R17-01); one noted before the address was kept with it still is.
pub fn beat_state(cache_root: &Path, cfg: &HubConfig) -> (Option<f64>, Option<String>) {
    let url = cfg.base_url();
    let state = std::fs::read(beat_path(cache_root))
        .ok()
        .and_then(|data| Json::parse(&data).ok())
        .and_then(|value| value.as_object().cloned())
        .filter(|state| state.get("url").and_then(Json::as_str).is_none_or(|was| was == url))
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
pub fn hub_error(cache_root: &Path, cfg: &HubConfig) -> Option<String> {
    beat_state(cache_root, cfg)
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

fn pacing_path(cache_root: &Path) -> PathBuf {
    cache_root.join("hub-pacing.json")
}

/// Keeps the pace and the version a Hub answered a heartbeat with, for the panel and `agent status`, with the Hub's
/// address: the version decides whether the board link carries the upload key, and a Hub left while its heartbeat was
/// out (held up to 19 s for 实时) must not speak for the next one (R17-01).
pub(crate) fn note_pacing(cache_root: &Path, cfg: &HubConfig, mode: &str, next: u64, hub_version: &str) {
    let record = Json::Object(object! {
        "schema" => 1, "url" => cfg.base_url(), "mode" => mode, "next" => next as i64, "hubVersion" => hub_version,
    });
    let path = pacing_path(cache_root);
    if std::fs::read(&path).ok().and_then(|data| Json::parse(&data).ok()).is_some_and(|kept| kept == record) {
        return;
    }
    let _ = files::make_directory(cache_root, 0o700);
    let _ = files::replace_atomically(&path, record.serialized().as_bytes(), ".hub-pacing-", || Ok(()));
}

/// What the Hub configured said of its pace and version at its last heartbeat: nothing when the record is another
/// Hub's, or from before the address was kept with it (the next heartbeat writes it again).
pub fn hub_pacing(cache_root: &Path, cfg: &HubConfig) -> Object {
    std::fs::read(pacing_path(cache_root))
        .ok()
        .and_then(|data| Json::parse(&data).ok())
        .and_then(|value| value.as_object().cloned())
        .filter(|kept| kept.get("schema") == Some(&Json::Int(1)))
        .filter(|kept| kept.get("url").and_then(Json::as_str) == Some(cfg.base_url().as_str()))
        .unwrap_or_default()
}

/// Forgets what the last Hub's heartbeats said (its version and pace, and a heartbeat that failed): after the
/// connection is changed, another Hub's version would put the upload key on the board link of one that may leave it in
/// the address bar, and its error would show until the first heartbeat (R15-18).
pub fn forget_hub_replies(cache_root: &Path) {
    let _ = std::fs::remove_file(pacing_path(cache_root));
    let _ = std::fs::remove_file(beat_path(cache_root));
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
    let _ = std::fs::remove_file(pacing_path(cache_root));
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
    send_hub_with(cfg, method, path, body, None, HTTP_TIMEOUT_SECS)
}

/// send_hub with the tag of what was read last, so an answer that hasn't changed comes back empty (304).
fn send_hub_with(
    cfg: &HubConfig,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
    if_none_match: Option<&str>,
    timeout: f64,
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
        Request { method, headers, body, timeout, follow_redirects: false, direct, limit: MAX_RESPONSE_BYTES },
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

/// A key's text in it: a word starting with a known key prefix and going on as a key does (sk-…, xai-…, AIza…,
/// ghp_…, even shortened or masked), or a bearer token. A name like Desk-Mac or Task-01 is not one: there the prefix
/// is inside a word (HUB-ACCT-7). Chinese, Japanese or Korean text written right before a key, with no space
/// (备用sk-proj-…), is no part of its word: those scripts don't put spaces between words (R15-08).
fn looks_like_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("bearer ") {
        return true;
    }
    let in_word = |c: char| c.is_alphanumeric() && !written_without_spaces(c);
    ["sk-", "xai-", "aiza", "ghp_"].iter().any(|prefix| {
        lower.match_indices(prefix).any(|(at, _)| {
            let starts_word = lower[..at].chars().next_back().is_none_or(|c| !in_word(c));
            let rest = &lower[at + prefix.len()..];
            let run = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').count();
            let masked = rest.chars().nth(run).is_some_and(|c| matches!(c, '…' | '*' | '•'));
            starts_word && (run >= 6 || (run >= 1 && masked))
        })
    })
}

/// A letter of a script written without spaces between words: Han (Chinese characters, kanji), kana, Hangul, and
/// their full-width forms.
fn written_without_spaces(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF
            | 0x2E80..=0x2FDF
            | 0x3040..=0x30FF
            | 0x3100..=0x312F
            | 0x3130..=0x318F
            | 0x31A0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3FFFF
    )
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
    // Strip email-like segments/tokens while keeping surrounding labels/percentages when safe (`R14-04`).
    let kept: Vec<String> = text
        .split(" · ")
        .filter_map(|part| {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                return None;
            }
            if !trimmed.contains('@') {
                return Some(trimmed.to_string());
            }
            // An address shown with most of it hidden (go7…@gmail.com) keeps its first letters (go7…), so two of
            // someone's accounts stay apart on the Hub; any other address goes.
            let words: Vec<&str> = trimmed
                .split_whitespace()
                .filter_map(|w| match w.split_once('@') {
                    Some((name, _)) if name.ends_with('…') && name.chars().count() <= 4 => Some(name),
                    Some(_) => None,
                    None => Some(w),
                })
                .map(|w| w.trim_matches(['(', ')', '（', '）', '<', '>', ',', ';']))
                .filter(|w| !w.is_empty())
                .collect();
            if words.is_empty() { None } else { Some(words.join(" ")) }
        })
        .collect();
    if kept.is_empty() { None } else { Some(kept.join(" · ")) }
}

fn sanitize_hub_label(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    redact_email_tokens(trimmed).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| fallback.to_string())
}

fn scrub_outbound_json(value: Json) -> Json {
    match value {
        Json::Array(items) => Json::Array(items.into_iter().map(scrub_outbound_json).collect()),
        Json::Object(map) => {
            let mut out = Object::new();
            for (k, v) in map.into_iter() {
                if matches!(
                    k.as_str(),
                    "fingerprint"
                        | "id"
                        | "kind"
                        | "currency"
                        | "level"
                        | "usageLevel"
                        | "shareLevel"
                        | "statusLight"
                        | "group"
                ) {
                    out.insert(k, v);
                    continue;
                }
                let cleaned = match v {
                    Json::String(s) => {
                        if k == "label" {
                            if s.trim().is_empty() {
                                Json::String(s)
                            } else {
                                Json::from(sanitize_hub_label(&s, "账号"))
                            }
                        } else if s.contains('@') || looks_like_secret(&s) {
                            Json::from(redact_email_tokens(&s).unwrap_or_default())
                        } else {
                            Json::String(s)
                        }
                    }
                    other => scrub_outbound_json(other),
                };
                out.insert(k, cleaned);
            }
            Json::Object(out)
        }
        other => other,
    }
}

fn subscription_cache_name(module: &str) -> Option<&'static str> {
    match module {
        "chatgpt" => Some("chatgpt"),
        "claude-subscription" => Some("claude_subscription"),
        "cursor-subscription" => Some("cursor_subscription"),
        "gemini-subscription" => Some("gemini_subscription"),
        "qoder-subscription" => Some("qoder_subscription"),
        "minimax" => Some("minimax"),
        _ => None,
    }
}

fn subscription_cache_sample(data: &Object, module: &str) -> (Option<String>, Option<f64>) {
    let Some(cache_name) = subscription_cache_name(module) else { return (None, None) };
    let payload = crate::module_rows::object(data, cache_name);
    let cache_fp = payload.get("_accountFp").and_then(Json::as_str).map(String::from);
    // When the figures were taken: Qoder's is when its log line was written (observedAt), not when the log was read,
    // which on a computer reading an old log later would look newer than another's fresh reading (R15-20).
    let sample_at = payload
        .get("updatedAt")
        .or_else(|| payload.get("capturedAt"))
        .or_else(|| payload.get("observedAt"))
        .or_else(|| payload.get("_fetchedAt"))
        .and_then(Json::number)
        .filter(|v| v.is_finite() && *v > 0.0);
    (cache_fp, sample_at)
}

fn is_mismatched_subscription_cache(
    state_dir: &Path,
    module: &str,
    primary_fp: &str,
    cache_fp: Option<&str>,
    sample_at: Option<f64>,
) -> bool {
    if let Some(cfp) = cache_fp {
        return cfp != primary_fp;
    }
    if let Some((prev_fp, prev_at)) = crate::multi_account::active_record(state_dir, module)
        && prev_fp != primary_fp
    {
        return sample_at.is_none_or(|t| t <= prev_at + 0.001);
    }
    false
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
    let data = runtime.cached_data();
    let entries = runtime.render(|| runtime.resource_panel_entries(&data));
    extract_hub_balances_and_subscriptions_with_runtime(runtime, &data, &entries)
}

/// Persists valid active subscription snapshots during local panel renders (`R14-08`) even when Hub is not
/// configured, honoring `R14-03` identity ownership so switched-away accounts retain their last valid reading.
pub fn record_local_subscription_snapshots(runtime: &Runtime, data: &Object, entries: &[Json], moment: f64) {
    let (_, subscriptions) = extract_services(entries, false);
    let state_dir = Path::new(&runtime.state_dir);
    for item in &subscriptions {
        let Some(obj) = item.as_object() else { continue };
        let Some(module) = obj.get("id").and_then(Json::as_str) else { continue };
        if (module == "chatgpt" && runtime.chatgpt_source() == "proxy") || module == "minimax" {
            continue;
        }
        let (primary_fp, primary_authentic) = crate::multi_account::subscription_fingerprint(runtime, module, None);
        if !primary_authentic || !primary_fp.starts_with("acct:") {
            continue;
        }
        let (cache_fp, sample_at) = subscription_cache_sample(data, module);
        if is_mismatched_subscription_cache(state_dir, module, &primary_fp, cache_fp.as_deref(), sample_at) {
            continue;
        }
        let value = obj.get("value").and_then(Json::as_str).unwrap_or("");
        let is_stale_reading = value.contains("截至") || value.contains("刷新失败") || value.contains("待更新");
        let percent = obj.get("percent").and_then(Json::number);
        let gauges = obj.get("gauges").and_then(Json::as_array).cloned().unwrap_or_default();
        if is_stale_reading || (percent.is_none() && gauges.is_empty()) {
            continue;
        }
        let alias = crate::multi_account::alias(state_dir, module, &primary_fp).unwrap_or_default();
        let details: Vec<Json> = obj
            .get("details")
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| {
                d.as_object()
                    .and_then(|o| o.get("detail"))
                    .and_then(Json::as_str)
                    .is_none_or(|s| !s.starts_with("已切换 · "))
            })
            .collect();
        crate::multi_account::record_snapshot(
            state_dir,
            module,
            &crate::multi_account::AccountSnapshot {
                fingerprint: primary_fp,
                label: if alias.is_empty() {
                    crate::multi_account::account_hint(runtime, module).unwrap_or_else(|| runtime.device_name())
                } else {
                    alias
                },
                captured_at: sample_at.unwrap_or(moment),
                value: value.to_string(),
                percent,
                level: obj.get("level").and_then(Json::as_str).unwrap_or("normal").to_string(),
                share_level: obj.get("shareLevel").and_then(Json::as_str).map(String::from),
                detail: obj.get("detail").and_then(Json::as_str).map(String::from),
                gauges,
                details,
            },
        );
    }
}

/// Extracts redacted API balances and subscriptions enriched with anonymized per-key / per-account fingerprints
/// for cross-device union merging on Starmeter Hub.
pub fn extract_hub_balances_and_subscriptions_with_runtime(
    runtime: &Runtime,
    data: &Object,
    entries: &[Json],
) -> (Vec<Json>, Vec<Json>) {
    let (mut balances, mut subscriptions) = extract_services(entries, true);
    let moment = now();
    let state_dir = Path::new(&runtime.state_dir);

    for item in &mut balances {
        if let Some(obj) = item.as_object_mut()
            && let Some(provider) = obj.get("id").and_then(Json::as_str).map(String::from)
        {
            let existing_details = obj.get("details").and_then(Json::as_array).cloned().unwrap_or_default();
            let structured = build_hub_api_keys(runtime, &provider, data, &existing_details);
            if !structured.is_empty() {
                obj.insert("keys", Json::Array(structured));
            }
        }
        let taken = std::mem::replace(item, Json::Null);
        *item = scrub_outbound_json(taken);
    }

    for item in &mut subscriptions {
        if let Some(obj) = item.as_object_mut()
            && let Some(module) = obj.get("id").and_then(Json::as_str).map(String::from)
        {
            let accounts = build_hub_subscription_accounts(runtime, state_dir, &module, data, obj, moment);
            if !accounts.is_empty() {
                obj.insert("accounts", Json::Array(accounts));
            }
        }
        let taken = std::mem::replace(item, Json::Null);
        *item = scrub_outbound_json(taken);
    }

    (balances, subscriptions)
}

fn build_hub_api_keys(runtime: &Runtime, provider: &str, data: &Object, details: &[Json]) -> Vec<Json> {
    let (key_entries, values) = runtime.api_values(provider, data);
    let mut out = Vec::new();
    for (entry, val) in key_entries.iter().zip(values.iter()) {
        let id = crate::py::str(entry.get("id"));
        let raw_label = entry.get("label").and_then(Json::as_str).unwrap_or("默认");
        let label = redact_email_tokens(raw_label).unwrap_or_else(|| "默认".into());
        let owner_vec = runtime.key_account(provider, entry);
        let owner = if owner_vec.len() == 2 && matches!(owner_vec[0].as_str(), "team" | "org") {
            Some((owner_vec[0].as_str(), owner_vec[1].as_str()))
        } else {
            None
        };
        let secret = runtime.entry_secret(provider, &id);
        let fingerprint = crate::multi_account::api_key_fingerprint(provider, &secret, owner).unwrap_or_else(|| {
            crate::multi_account::hash_fingerprint("key", provider, &format!("{}:{id}", runtime.device_id()))
        });
        let kind = val.get("kind").and_then(Json::as_str).unwrap_or("status");
        let raw_text = val.get("text").and_then(Json::as_str).unwrap_or("");
        let Some(value_text) = redact_email_tokens(raw_text) else { continue };
        let failed = val.get("failed").is_some_and(Json::is_truthy);
        let mut row = object! {
            "fingerprint" => fingerprint,
            "label" => label.as_str(),
            "kind" => kind,
            "value" => value_text,
            "failed" => failed,
        };
        if let Some(amount) = val.get("amount").filter(|v| v.as_bool().is_none()).and_then(Json::number)
            && amount.is_finite()
        {
            row.insert("amount", amount);
        }
        if let Some(currency) = val.get("currency").and_then(Json::as_str).filter(|s| !s.is_empty()) {
            row.insert("currency", currency);
        }
        if let Some(at) = val.get("at").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0) {
            row.insert("asOf", at);
        }
        if let Some(matched) = details.iter().find_map(|d| {
            let d_obj = d.as_object()?;
            (d_obj.get("label").and_then(Json::as_str) == Some(label.as_str())).then_some(d_obj)
        }) {
            if let Some(d_text) = matched.get("detail").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                row.insert("detail", d_text);
            }
            if let Some(sub) = matched.get("children").and_then(Json::as_array).filter(|a| !a.is_empty()) {
                row.insert("details", Json::Array(sub.clone()));
            }
        }
        out.push(Json::Object(row));
    }
    out
}

fn build_hub_subscription_accounts(
    runtime: &Runtime,
    state_dir: &Path,
    module: &str,
    data: &Object,
    item: &Object,
    moment: f64,
) -> Vec<Json> {
    let mut out: Vec<Json> = Vec::new();
    let mut active_fps: HashSet<String> = HashSet::new();

    // Case 1: ChatGPT via OpenCodex proxy (already multi-account)
    if module == "chatgpt" && runtime.chatgpt_source() == "proxy" {
        let accounts = crate::py::dict(crate::module_rows::object(data, "accounts").get("accounts"))
            .as_array()
            .cloned()
            .unwrap_or_default();
        let quotas = crate::py::dict(crate::module_rows::object(data, "quota").get("quotas"))
            .as_object()
            .cloned()
            .unwrap_or_default();
        let fetched = crate::module_rows::object(data, "quota")
            .get("_fetchedAt")
            .and_then(Json::number)
            .filter(|v| v.is_finite() && *v > 0.0);
        for (idx, raw) in accounts.iter().enumerate() {
            let Some(fields) = raw.as_object() else { continue };
            let raw_id = fields.get("id").and_then(Json::as_str).unwrap_or("");
            let fp = crate::multi_account::opencodex_account_fingerprint(runtime, raw_id, idx);
            active_fps.insert(fp.clone());
            let fallback_label = format!("账号 {}", idx + 1);
            let legacy = crate::multi_account::opencodex_legacy_fingerprint(raw_id, idx, &runtime.device_id());
            let alias = crate::multi_account::alias(state_dir, module, &fp)
                .or_else(|| crate::multi_account::alias(state_dir, module, &legacy))
                .and_then(|a| redact_email_tokens(&a))
                .filter(|s| !s.trim().is_empty());
            let raw_name = fields
                .get("logLabel")
                .and_then(Json::as_str)
                .and_then(redact_email_tokens)
                .filter(|s| !s.trim().is_empty());
            let label = alias.or(raw_name).unwrap_or(fallback_label);
            let quota = quotas
                .get(raw_id)
                .or_else(|| fields.get("quota"))
                .and_then(Json::as_object)
                .cloned()
                .unwrap_or_default();
            let used = quota.get("weeklyPercent").and_then(Json::python_float).map(|u| u.clamp(0.0, 100.0));
            let state_suffix = if fields.get("paused").is_some_and(Json::is_truthy) {
                " · 暂停"
            } else if fields.get("needsReauth").is_some_and(Json::is_truthy) {
                " · 需登录"
            } else {
                ""
            };
            let value = match used {
                Some(u) => format!("{}{state_suffix}", crate::rows::used_text(u)),
                None => format!("额度待同步{state_suffix}"),
            };
            let level = used
                .and_then(|u| crate::rows::usage_level(Some(u), false).as_str().map(String::from))
                .unwrap_or_else(|| "normal".into());
            let mut acc = object! {
                "fingerprint" => fp,
                "label" => label,
                "value" => value,
                "level" => level,
                "stale" => false,
            };
            if let Some(at) = fetched {
                acc.insert("asOf", at);
            }
            if let Some(u) = used {
                acc.insert("percent", u);
                acc.insert(
                    "gauges",
                    Json::Array(vec![
                        object! { "label" => "本周", "used" => u, "level" => acc.get("level").cloned().unwrap_or_else(|| Json::from("normal")), "place" => 0 }.into(),
                    ]),
                );
            }
            out.push(Json::Object(acc));
        }
        return out;
    }

    // Case 2: MiniMax subscription with any configured key(s) (default and/or named keys, `R14-01`)
    if module == "minimax" {
        let keys = runtime.minimax_keys();
        if !keys.is_empty() {
            for entry in &keys {
                let id = crate::py::str(entry.get("id"));
                let cache = crate::py::str(entry.get("cache"));
                let secret = runtime.entry_secret("minimax", &id);
                let fp = crate::multi_account::api_key_fingerprint("minimax", &secret, None).unwrap_or_else(|| {
                    crate::multi_account::hash_fingerprint("key", "minimax", &format!("{}:{id}", runtime.device_id()))
                });
                active_fps.insert(fp.clone());
                let raw_label = entry.get("label").and_then(Json::as_str).unwrap_or("默认");
                let label = crate::multi_account::alias(state_dir, "minimax", &fp)
                    .and_then(|a| redact_email_tokens(&a))
                    .or_else(|| redact_email_tokens(raw_label))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "默认".into());
                if let Some(acc) = runtime.minimax_account_hub_object(&fp, &label, &cache, data, moment) {
                    out.push(Json::Object(acc));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    // Case 3: Standard single-client subscription (+ extra configured directories + switched-account snapshots)
    let (primary_fp, primary_authentic) = crate::multi_account::subscription_fingerprint(runtime, module, None);
    active_fps.insert(primary_fp.clone());

    // Its name here (an alias, or the address it gave with most of it hidden) and the Hub's, cut further: the
    // snapshot kept on this computer keeps this one's, which tells two accounts apart (R15-19).
    let local_label = crate::multi_account::alias(state_dir, module, &primary_fp)
        .or_else(|| primary_authentic.then(|| crate::multi_account::account_hint(runtime, module)).flatten());
    let primary_label = local_label.as_deref().map(|a| sanitize_hub_label(a, "")).unwrap_or_default();
    let (cache_fp, sample_at) = subscription_cache_sample(data, module);
    let mismatched = is_mismatched_subscription_cache(state_dir, module, &primary_fp, cache_fp.as_deref(), sample_at);

    if mismatched {
        // The cached reading belongs to a previously signed-in account (`R14-03`): do NOT attribute it to the new
        // account or write a snapshot for the new account until its own fresh reading succeeds.
        let primary = object! {
            "fingerprint" => primary_fp,
            "label" => primary_label,
            "value" => "待同步",
            "level" => "normal",
            "stale" => false,
        };
        out.push(Json::Object(primary));
    } else {
        let value = item.get("value").and_then(Json::as_str).unwrap_or("").to_string();
        let level = item.get("level").and_then(Json::as_str).unwrap_or("normal").to_string();
        let percent = item.get("percent").and_then(Json::number);
        let share_level = item.get("shareLevel").and_then(Json::as_str).map(String::from);
        let detail = item.get("detail").and_then(Json::as_str).map(String::from);
        let gauges = item.get("gauges").and_then(Json::as_array).cloned().unwrap_or_default();
        let details = item.get("details").and_then(Json::as_array).cloned().unwrap_or_default();

        // Strip any already-appended switched-snapshot section rows from primary details if present.
        let primary_details: Vec<Json> = details
            .into_iter()
            .filter(|d| {
                d.as_object()
                    .and_then(|o| o.get("detail"))
                    .and_then(Json::as_str)
                    .is_none_or(|s| !s.starts_with("已切换 · "))
            })
            .collect();

        let is_stale_reading = value.contains("截至") || value.contains("刷新失败") || value.contains("待更新");
        if primary_authentic && !is_stale_reading && (percent.is_some() || !gauges.is_empty()) {
            let snap_label = local_label.clone().unwrap_or_else(|| runtime.device_name());
            crate::multi_account::record_snapshot(
                state_dir,
                module,
                &crate::multi_account::AccountSnapshot {
                    fingerprint: primary_fp.clone(),
                    label: snap_label,
                    captured_at: sample_at.unwrap_or(moment),
                    value: value.clone(),
                    percent,
                    level: level.clone(),
                    share_level: share_level.clone(),
                    detail: detail.clone(),
                    gauges: gauges.clone(),
                    details: primary_details.clone(),
                },
            );
        }

        let mut primary = object! {
            "fingerprint" => primary_fp,
            "label" => primary_label,
            "value" => value,
            "level" => level,
            "stale" => is_stale_reading,
        };
        if let Some(at) = sample_at {
            primary.insert("asOf", at);
        }
        if let Some(p) = percent {
            primary.insert("percent", p);
        }
        if let Some(sl) = share_level {
            primary.insert("shareLevel", sl);
        }
        if let Some(d) = detail {
            primary.insert("detail", d);
        }
        if !gauges.is_empty() {
            primary.insert("gauges", Json::Array(gauges));
        }
        if !primary_details.is_empty() {
            primary.insert("details", Json::Array(primary_details));
        }
        out.push(Json::Object(primary));
    }

    // Append extra configured local directories (ChatGPT CODEX_HOME / Claude CLAUDE_CONFIG_DIR)
    for (idx, dir) in crate::multi_account::directories(state_dir, module).into_iter().enumerate() {
        let (dir_fp, _) = crate::multi_account::subscription_fingerprint(runtime, module, Some(&dir.path));
        if !active_fps.insert(dir_fp.clone()) {
            continue;
        }
        let fallback = format!("账号 {}", idx + 2);
        let raw_label = crate::multi_account::alias(state_dir, module, &dir_fp).unwrap_or(dir.label);
        let label = sanitize_hub_label(&raw_label, &fallback);
        if let Some(acc) = runtime.extra_dir_hub_object(module, &dir.id, &dir_fp, &label, data, moment) {
            out.push(Json::Object(acc));
        }
    }

    // Append non-active historical switched-account snapshots
    for snap in crate::multi_account::other_snapshots(state_dir, module, &active_fps, moment) {
        let label = sanitize_hub_label(&snap.label, "历史账号");
        let mut acc = object! {
            "fingerprint" => snap.fingerprint,
            "label" => label,
            "value" => snap.value,
            "level" => "normal",
            "stale" => false,
            "switched" => true,
            "asOf" => snap.captured_at,
        };
        if let Some(p) = snap.percent {
            acc.insert("percent", p);
        }
        if !snap.gauges.is_empty() {
            acc.insert("gauges", Json::Array(snap.gauges));
        }
        if !snap.details.is_empty() {
            acc.insert("details", Json::Array(snap.details));
        }
        out.push(Json::Object(acc));
    }

    out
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
                let pull_resp = send_hub_with(&cfg, "GET", &path, None, known.as_deref(), HTTP_TIMEOUT_SECS)?;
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
    let timeout = if body.get("wait").is_some_and(Json::is_truthy) { HELD_TIMEOUT_SECS } else { HTTP_TIMEOUT_SECS };
    let resp = send_hub_with(
        cfg,
        "POST",
        "/api/v1/heartbeat",
        Some(Json::Object(body).serialized().into_bytes()),
        None,
        timeout,
    )?;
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

/// Wait for both lanes before removing this device. An older heartbeat must not re-create it after DELETE: the
/// configuration goes first, so no new heartbeat starts (the reporter checks it under hub-beat.lock before sending),
/// and the last DELETE is sent holding hub-beat.lock, once the heartbeat out has come back. The Hub may hold that one
/// up to 19 s for 实时 (`wait`) and answers it when the device is removed, so while it is out the DELETE is sent every
/// second rather than leaving only after the hold (R15-14).
pub fn disconnect(runtime: &Runtime) -> Result<(), String> {
    let state = Path::new(&runtime.state_dir);
    let cache = Path::new(&runtime.cache_dir);
    runtime
        .with_lock("hub-sync.lock", true, || {
            let Some(cfg) = load_config(state) else {
                clear_config(state, cache);
                return Ok(());
            };
            let device = runtime.device_id();
            let _ = std::fs::remove_file(config_path(state));
            let leave = || {
                let removed = delete_device_on(&cfg, &device);
                clear_config(state, cache);
                removed
            };
            let started = std::time::Instant::now();
            let mut nudged = started;
            loop {
                if let Some(removed) = runtime.with_lock("hub-beat.lock", false, leave) {
                    return removed;
                }
                // No heartbeat is out longer than its own timeout: past that the lock is waited for as before.
                if started.elapsed().as_secs_f64() > HELD_TIMEOUT_SECS {
                    return runtime
                        .with_lock("hub-beat.lock", true, leave)
                        .ok_or_else(|| String::from("Hub heartbeat lock unavailable"))?;
                }
                if nudged.elapsed() >= std::time::Duration::from_secs(1) {
                    let _ = delete_device_on(&cfg, &device);
                    nudged = std::time::Instant::now();
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        })
        .ok_or_else(|| String::from("Hub sync lock unavailable"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_sk_inside_a_word_is_no_key_and_a_hidden_address_keeps_its_first_letters() {
        for name in ["Desk-Mac", "Task-01", "risk-free plan", "Ask-me"] {
            assert!(!looks_like_secret(name), "{name} is no key");
            assert_eq!(sanitize_hub_label(name, "x"), name);
        }
        for key in [
            "sk-proj-abcdef123456",
            "sk-ab12…ef34",
            "key xai-ABCDEFGHIJ",
            "AIzaSyA1234567",
            "ghp_abcdefgh",
            "Bearer abc",
        ] {
            assert!(looks_like_secret(key), "{key} is a key");
        }
        // An address with most of it hidden keeps its first letters; a whole one goes.
        assert_eq!(sanitize_hub_label("go7…@gmail.com", "x"), "go7…");
        assert_eq!(sanitize_hub_label("someone@example.com", "fallback"), "fallback");
        assert_eq!(sanitize_hub_label("个人 · a…@x.io", "x"), "个人 · a…");
    }

    /// R15-08: Chinese, Japanese or Korean written right before a key, no space between, doesn't hide it; a Latin
    /// word around the prefix (accents included) still does, as in Désk-Mac.
    #[test]
    fn a_key_written_right_after_chinese_text_is_still_a_key() {
        for key in [
            "备用sk-proj-1234567890",
            "主账号sk-ant-api03-abcdef",
            "我的AIzaSyAbcdef1234",
            "工作用xai-ABCDEFGHIJ",
            "キーsk-abcdef123456",
            "키ghp_abcdefgh12",
            "备用sk-ab…",
        ] {
            assert!(looks_like_secret(key), "{key} is a key");
            assert_eq!(sanitize_hub_label(key, "账号"), "账号", "{key} never goes to the Hub");
        }
        for name in ["Desk-Mac", "Task-01", "risk-free", "Désk-machine", "备用 Desk-Mac", "公司Task-01"] {
            assert!(!looks_like_secret(name), "{name} is no key");
        }
    }

    /// R15-20: Qoder's figures are as of when its log line was written, not when the log was read.
    #[test]
    fn a_qoder_reading_is_as_of_its_log_line() {
        let data = object! {
            "qoder_subscription" => object! { "observedAt" => 1_800_000_000.0, "_fetchedAt" => 1_800_003_600.0 },
            "claude_subscription" => object! { "updatedAt" => 1_800_000_100.0, "_fetchedAt" => 1_800_003_600.0 },
            "cursor_subscription" => object! { "_fetchedAt" => 1_800_003_600.0 },
        };
        assert_eq!(subscription_cache_sample(&data, "qoder-subscription").1, Some(1_800_000_000.0));
        assert_eq!(subscription_cache_sample(&data, "claude-subscription").1, Some(1_800_000_100.0));
        assert_eq!(subscription_cache_sample(&data, "cursor-subscription").1, Some(1_800_003_600.0));
    }

    /// R15-19: the Hub gets an account's hidden address cut to its first letters, while the snapshot kept on this
    /// computer keeps the address with its domain, which tells two accounts apart here.
    #[test]
    fn the_snapshot_kept_here_keeps_the_hidden_address_the_hub_gets_cut() {
        let root = std::env::temp_dir().join(format!("starmeter-r15-19-{}", crate::runtime::random_hex(8)));
        let (home, state) = (root.join("home"), root.join("state"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            home.join(".claude.json"),
            r#"{"oauthAccount":{"organizationUuid":"org-A","accountUuid":"usr-A","emailAddress":"someone@privaterelay.appleid.com"}}"#,
        )
        .unwrap();
        let runtime = Runtime::new(
            [
                ("HOME".into(), home.to_string_lossy().into_owned()),
                ("CLAUDE_CONFIG_DIR".into(), home.to_string_lossy().into_owned()),
                ("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".into(), root.join("cache").to_string_lossy().into_owned()),
            ]
            .into(),
            "starmeter",
        );
        let (fp, known) = crate::multi_account::subscription_fingerprint(&runtime, "claude-subscription", None);
        assert!(known);
        let at = now() - 30.0;
        let data = object! {
            "claude_subscription" => object! {
                "updatedAt" => at, "_fetchedAt" => at, "_accountFp" => fp.as_str(),
                "windows" => Json::Array(vec![object! { "label" => "本周", "used" => 40.0 }.into()]),
            },
        };
        let entries = vec![
            object! {
                "module" => "claude-subscription", "label" => "Claude 订阅", "value" => "本周已用 40%",
                "usageLevel" => "normal", "share" => 0.4,
                "gauges" => Json::Array(vec![object! { "label" => "本周", "used" => 40.0, "level" => "normal", "place" => 0 }.into()]),
            }
            .into(),
        ];
        let (_, subs) = extract_hub_balances_and_subscriptions_with_runtime(&runtime, &data, &entries);
        let sent = Json::Array(subs.clone()).serialized();
        assert!(!sent.contains("@"), "{sent}");
        let accounts = subs[0].get("accounts").and_then(Json::as_array).unwrap();
        let row = accounts.iter().find(|a| a.get("fingerprint").and_then(Json::as_str) == Some(fp.as_str())).unwrap();
        assert_eq!(row.get("label").and_then(Json::as_str), Some("som…"));
        let kept = crate::multi_account::load(&state);
        let label = kept
            .get("snapshots")
            .and_then(|all| all.get("claude-subscription"))
            .and_then(|per| per.get(&fp))
            .and_then(|snap| snap.get("label"))
            .and_then(Json::as_str);
        assert_eq!(label, Some("som…@privaterelay.appleid.com"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_heartbeat_is_the_hubs_error_until_one_goes_through() {
        let cache = std::env::temp_dir().join(format!("starmeter-hub-beat-{}", crate::runtime::random_hex(8)));
        std::fs::create_dir_all(&cache).unwrap();
        let mut state = Object::new();
        state.insert("lastOkAt", now());
        save_sync_state(&cache, &state);
        let cfg = HubConfig { url: "https://hub.example/".into(), token: "key".into(), pull: true, live: true };
        assert_eq!(hub_error(&cache, &cfg), None, "the last sync went through");
        record_beat(&cache, &cfg, Err("心跳上报失败（HTTP 401）"));
        assert_eq!(hub_error(&cache, &cfg).as_deref(), Some("心跳上报失败（HTTP 401）"));
        record_beat(&cache, &cfg, Ok(()));
        assert_eq!(hub_error(&cache, &cfg), None);
        assert!(beat_state(&cache, &cfg).0.is_some());
        // Another Hub's heartbeat is not this one's: neither its error nor when it went through (R17-01).
        let other = HubConfig { url: "https://other.example".into(), ..cfg.clone() };
        record_beat(&cache, &other, Err("心跳上报失败（HTTP 401）"));
        assert_eq!(beat_state(&cache, &cfg), (None, None));
        assert!(beat_state(&cache, &other).1.is_some());
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn leaving_the_hub_answers_a_held_heartbeat_instead_of_waiting_it_out() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::{Arc, Condvar, Mutex};
        use std::time::{Duration, Instant};

        // A Hub that holds a waiting heartbeat 15 s, unless the device is removed meanwhile, as the Hub does.
        type Fake = Arc<(Mutex<(bool, Vec<&'static str>)>, Condvar)>;
        fn serve(fake: &Fake, mut stream: TcpStream) {
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            let head_end = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    return;
                }
                request.extend_from_slice(&buf[..n]);
                if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break at + 4;
                }
            };
            let head = String::from_utf8_lossy(&request[..head_end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            while request.len() < head_end + length {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
            }
            let (lock, wake) = &**fake;
            let body = if head.starts_with("delete ") {
                let mut state = lock.lock().unwrap();
                state.0 = true;
                state.1.push("delete");
                wake.notify_all();
                r#"{"deleted":true}"#
            } else {
                let until = Instant::now() + Duration::from_secs(15);
                let mut state = lock.lock().unwrap();
                while !state.0 && Instant::now() < until {
                    state = wake.wait_timeout(state, until.saturating_duration_since(Instant::now())).unwrap().0;
                }
                state.1.push("heartbeat answered");
                r#"{"ok":true,"next":10,"mode":"normal","sendUsage":false}"#
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
        let fake: Fake = Arc::new((Mutex::new((false, Vec::new())), Condvar::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn({
            let fake = fake.clone();
            move || {
                for stream in listener.incoming().flatten() {
                    let fake = fake.clone();
                    std::thread::spawn(move || serve(&fake, stream));
                }
            }
        });

        let base = std::env::temp_dir().join(format!("starmeter-hub-leave-{}", crate::runtime::random_hex(8)));
        let state = base.join("state");
        let cache = base.join("cache");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        let cfg = HubConfig { url: format!("http://{addr}"), token: "test-token".into(), pull: false, live: true };
        save_config(&state, &cfg).unwrap();
        let mut env = std::collections::HashMap::new();
        env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
        env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
        let rt = Runtime::new(env, "starmeter");

        // The reporter's heartbeat is out and held, under hub-beat.lock as `Reporter::beat` sends it.
        let beating = std::thread::spawn({
            let (cache, cfg) = (PathBuf::from(&rt.cache_dir), cfg.clone());
            move || {
                std::fs::create_dir_all(&cache).unwrap();
                let _lock = crate::platform::lock(&cache.join("hub-beat.lock"), true).unwrap();
                heartbeat(&cfg, object! { "device" => "dev-1", "wait" => true })
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        disconnect(&rt).expect("left the Hub");
        let took = started.elapsed();
        assert!(took < Duration::from_secs(5), "left after {took:?}, not when the hold ended");
        assert!(beating.join().unwrap().is_ok());
        assert!(load_config(&state).is_none());
        let log = fake.0.lock().unwrap().1.clone();
        assert_eq!(log.first(), Some(&"delete"), "the removal answered the held heartbeat: {log:?}");
        assert!(log.contains(&"heartbeat answered"));
        assert_eq!(log.last(), Some(&"delete"), "the last DELETE comes after the heartbeat came back: {log:?}");

        let _ = std::fs::remove_dir_all(&base);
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

    #[test]
    fn r14_identity_binding_redaction_stable_digest_and_local_snapshots() {
        let root = std::env::temp_dir().join(format!("starmeter-r14-{}", crate::runtime::random_hex(8)));
        let home = root.join("home");
        let state = root.join("state");
        let cache = root.join("cache");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();

        let make_rt = || {
            Runtime::new(
                [
                    ("HOME".into(), home.to_string_lossy().into_owned()),
                    ("CLAUDE_CONFIG_DIR".into(), home.to_string_lossy().into_owned()),
                    ("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned()),
                    ("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned()),
                ]
                .into(),
                "starmeter",
            )
        };

        // 1. Account A active with 83% at T1 = 1_796_570_000.0
        std::fs::write(
            home.join(".claude.json"),
            r#"{"oauthAccount":{"organizationUuid":"org-A","accountUuid":"usr-A"}}"#,
        )
        .unwrap();
        let rt = make_rt();
        let (fp_a, auth_a) = crate::multi_account::subscription_fingerprint(&rt, "claude-subscription", None);
        assert!(auth_a);
        // R14-04: set an email as alias on A — must NEVER leak into serialized Hub payload!
        crate::multi_account::set_alias(&state, "claude-subscription", &fp_a, Some("office@example.invalid")).unwrap();

        let t1 = 1_796_570_000.0;
        let data_a = object! {
            "claude_subscription" => object! {
                "updatedAt" => t1,
                "_fetchedAt" => t1,
                "_accountFp" => fp_a.as_str(),
                "windows" => Json::Array(vec![object! { "label" => "本周", "used" => 83.0 }.into()]),
            },
        };
        let entries_a = vec![
            object! {
                "module" => "claude-subscription",
                "label" => "Claude 订阅",
                "value" => "本周已用 83%",
                "usageLevel" => "warning",
                "share" => 0.83,
                "gauges" => Json::Array(vec![object! { "label" => "本周", "used" => 83.0, "level" => "warning", "place" => 0 }.into()]),
            }
            .into(),
        ];

        // R14-06: two exports separated by 25ms produce identical subscriptions JSON (no `now()` churn in `asOf`)
        let (_, subs_1) = extract_hub_balances_and_subscriptions_with_runtime(&rt, &data_a, &entries_a);
        std::thread::sleep(std::time::Duration::from_millis(25));
        let (_, subs_2) = extract_hub_balances_and_subscriptions_with_runtime(&rt, &data_a, &entries_a);
        assert_eq!(Json::Array(subs_1.clone()).serialized(), Json::Array(subs_2).serialized());
        assert!(!Json::Array(subs_1).serialized().contains("office@example.invalid"), "R14-04: email must be redacted");

        // R14-03: Switch local login from A to B while cache STILL holds A's 83% at T1
        std::fs::write(
            home.join(".claude.json"),
            r#"{"oauthAccount":{"organizationUuid":"org-B","accountUuid":"usr-B"}}"#,
        )
        .unwrap();
        let rt_b = make_rt();
        let (fp_b, auth_b) = crate::multi_account::subscription_fingerprint(&rt_b, "claude-subscription", None);
        assert!(auth_b && fp_b != fp_a);
        crate::multi_account::set_alias(&state, "claude-subscription", &fp_b, Some("公司")).unwrap();
        let (_, subs_b_stale_cache) = extract_hub_balances_and_subscriptions_with_runtime(&rt_b, &data_a, &entries_a);
        let accts = subs_b_stale_cache[0].get("accounts").and_then(Json::as_array).unwrap();
        let b_row = accts.iter().find(|a| a.get("fingerprint").and_then(Json::as_str) == Some(fp_b.as_str())).unwrap();
        let a_row = accts.iter().find(|a| a.get("fingerprint").and_then(Json::as_str) == Some(fp_a.as_str())).unwrap();
        assert_eq!(b_row.get("value").and_then(Json::as_str), Some("待同步"), "R14-03: B must not inherit A's 83%");
        assert!(b_row.get("percent").is_none());
        assert_eq!(b_row.get("label").and_then(Json::as_str), Some("公司"), "normal alias preserved");
        assert_eq!(a_row.get("value").and_then(Json::as_str), Some("本周已用 83%"));
        assert_eq!(a_row.get("switched").and_then(Json::as_bool), Some(true));

        // R14-08: Local snapshot recording without Hub persists B's fresh reading at T2 > T1
        let t2 = t1 + 120.0;
        let data_b = object! {
            "claude_subscription" => object! {
                "updatedAt" => t2,
                "_fetchedAt" => t2,
                "_accountFp" => fp_b.as_str(),
                "windows" => Json::Array(vec![object! { "label" => "本周", "used" => 18.0 }.into()]),
            },
        };
        let entries_b = vec![
            object! {
                "module" => "claude-subscription",
                "label" => "Claude 订阅",
                "value" => "本周已用 18%",
                "usageLevel" => "normal",
                "share" => 0.18,
            }
            .into(),
        ];
        record_local_subscription_snapshots(&rt_b, &data_b, &entries_b, t2);
        let others_for_a = crate::multi_account::other_snapshots(
            &state,
            "claude-subscription",
            &[fp_a.clone()].into_iter().collect(),
            t2 + 10.0,
        );
        assert_eq!(others_for_a.len(), 1);
        assert_eq!(others_for_a[0].value, "本周已用 18%");
        assert!((others_for_a[0].captured_at - t2).abs() < 1e-6);

        // R14-02: Claude extra dir in default local mode must NOT return primary desktop App's 83%
        let dir_b = root.join("claude-b");
        std::fs::create_dir_all(&dir_b).unwrap();
        let (extra_payload, _) = rt_b.claude_extra_dir_load("aabbccdd", dir_b.to_str().unwrap());
        assert_eq!(extra_payload.unwrap().get("state").and_then(Json::as_str), Some("待同步"));

        // R14-09: resource_cache_names matches claude_subscription@dir-*
        let loaders = vec![
            "claude_subscription".to_string(),
            "claude_subscription@dir-aabbccdd".to_string(),
            "deepseek".to_string(),
        ];
        let matched = rt_b.resource_cache_names("claude-subscription", &loaders);
        assert_eq!(matched, vec!["claude_subscription", "claude_subscription@dir-aabbccdd"]);

        // R14-01: MiniMax single named key uses `key:` fingerprint (identical across devices), never `dev:`
        let named_id =
            crate::keys::add(&state, "minimax", "中国站", "mm-secret-key-001", object! { "region" => "china" })
                .unwrap();
        let mm_data = object! {
            format!("minimax@{named_id}") => object! {
                "_fetchedAt" => t2,
                "windows" => Json::Array(vec![object! { "name" => "5 小时", "remaining" => 40.0 }.into()]),
            },
        };
        let mm_entries = vec![
            object! {
                "module" => "minimax",
                "label" => "MiniMax 订阅",
                "value" => "已用 60%",
                "usageLevel" => "normal",
                "share" => 0.60,
            }
            .into(),
        ];
        let (_, mm_subs) = extract_hub_balances_and_subscriptions_with_runtime(&rt_b, &mm_data, &mm_entries);
        let mm_fp = mm_subs[0].get("accounts").and_then(Json::as_array).unwrap()[0]
            .get("fingerprint")
            .and_then(Json::as_str)
            .unwrap();
        assert!(mm_fp.starts_with("key:"), "R14-01: named MiniMax key must produce key: fingerprint, got {mm_fp}");
        assert_eq!(mm_fp, crate::multi_account::api_key_fingerprint("minimax", "mm-secret-key-001", None).unwrap());

        let _ = std::fs::remove_dir_all(&root);
    }
}
