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
        self.url.trim().trim_end_matches('/').to_string()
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
    let _ = std::fs::remove_dir_all(cache_dir(cache_root));
    let _ = std::fs::remove_file(state_cache_path(cache_root));
    let _ = std::fs::remove_file(cache_root.join("hub-pacing.json"));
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
        Some(last) if current_now - last >= 0.0 && current_now - last < SYNC_INTERVAL_SECS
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
    let url = format!("{}{path}", cfg.base_url());
    let direct = crate::host::local_address(&url);
    let mut headers = vec![
        ("Authorization", format!("Bearer {}", cfg.token)),
        ("User-Agent", format!("Starmeter/{}", crate::VERSION)),
    ];
    if body.is_some() {
        headers.push(("Content-Type", "application/json; charset=utf-8".into()));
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
        401 | 403 => Err("Hub Agent Token 无效（HTTP 401）".into()),
        404 => Err("找不到 Hub 鉴权接口，请确认 Hub 已更新到最新版本（HTTP 404）".into()),
        code => Err(format!("连接 Hub 失败（HTTP {code}）")),
    }
}

/// Extracts redacted API remaining balance / spend readings and subscription progress from already-built panel
/// entries (ZERO keys, ZERO raw credentials, ZERO nested `render()` calls; `WID-1`, `WID-4`).
pub fn extract_balances_and_subscriptions(entries: &[Json]) -> (Vec<Json>, Vec<Json>) {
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

        if value.is_empty()
            || matches!(
                value,
                "未配置" | "待同步" | "无花费权限" | "打开 Antigravity 后显示" | "未发现 Antigravity" | "已标记"
            )
        {
            continue;
        }
        if service.category == "API" && (value.starts_with("余额") || value.starts_with("本月已用")) {
            balances.push(
                object! {
                    "id" => module,
                    "label" => label,
                    "value" => value,
                    "level" => level,
                }
                .into(),
            );
        } else if service.category == "订阅" {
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
            subscriptions.push(Json::Object(item));
        }
    }
    (balances, subscriptions)
}

/// Convenience wrapper for background Hub uploads outside `panel_snapshot`.
pub fn collect_balances_and_subscriptions(runtime: &Runtime) -> (Vec<Json>, Vec<Json>) {
    let entries = runtime.render(|| runtime.resource_panel_entries(&runtime.cached_data()));
    extract_balances_and_subscriptions(&entries)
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
            && current_now - last < SYNC_INTERVAL_SECS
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
                let pull_resp = send_hub(&cfg, "GET", &format!("/api/v1/devices?exclude={my_id}"), None)?;
                if pull_resp.status == 200
                    && let Ok(Json::Object(obj)) = Json::parse(&pull_resp.body)
                    && let Some(arr) = obj.get("devices").and_then(Json::as_array)
                {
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
    let resp = send_hub(&cfg, "DELETE", &format!("/api/v1/devices/{device_id}"), None)?;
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
pub fn sync_report(runtime: &Runtime, force: bool) -> Result<usize, String> {
    let cache = Path::new(&runtime.cache_dir);
    if !force && !is_due(cache, false) {
        return Ok(0);
    }
    let state = load_sync_state(cache);
    let mut payload = runtime.build_device_payload();
    let readings = service_readings(runtime);
    let digest = usage_digest(&payload, &readings);
    let age = now() - state.get("lastUploadAt").and_then(Json::number).unwrap_or(0.0);
    if force || state.get("usageRev").and_then(Json::as_str) != Some(&digest) || !(0.0..1800.0).contains(&age) {
        for (range, _) in crate::runtime::RANGES {
            runtime.with_lock("range-refresh.lock", true, || runtime.range_usage(Some(range), Some(60.0)));
        }
        payload = runtime.build_device_payload();
    }
    sync_with_readings(runtime, &payload, readings, force)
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
