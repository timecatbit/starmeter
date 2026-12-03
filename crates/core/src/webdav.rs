//! Built-in WebDAV multi-device sync (`starmeter-devices/<device-id>.json`): lets macOS, Windows and Linux users
//! combine and inspect multiple computers' usage through any standard WebDAV service (Nutstore/坚果云, Alist/OpenList,
//! Synology/fnOS NAS, Nextcloud…) without a VPS or fragile OS drive mounts.
//!
//! Credentials live solely in `<state_dir>/keys/webdav.json` (0700/0600), never in `preferences.json`. Remote files are
//! mirrored into `<cache_dir>/webdav-devices/` asynchronously in background refreshes with strict HTTP timeouts and
//! `ETag` conditional GETs so opening the panel never blocks on the network.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::devices::{FOLDER, is_safe_device_filename};
use crate::files;
use crate::http::{self, Request};
use crate::json::{Json, Object};
use crate::object;
use crate::py;
use crate::runtime::{Runtime, now};

const SYNC_INTERVAL_SECS: f64 = 600.0;
const KEEPALIVE_PUT_SECS: f64 = 24.0 * 3600.0;
const HTTP_TIMEOUT_SECS: f64 = 20.0;
const MAX_DEVICE_BYTES: usize = 4 << 20;
const MANIFEST_NAME: &str = "_manifest.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebDavConfig {
    pub url: String,
    pub username: String,
    pub password: String,
}

/// Returns true iff `a` and `b` point to the exact same `(scheme, host, port)` origin (`DAV-2`).
pub fn same_origin(a: &str, b: &str) -> bool {
    let Ok(ua) = reqwest::Url::parse(a.trim()) else { return false };
    let Ok(ub) = reqwest::Url::parse(b.trim()) else { return false };
    ua.scheme() == ub.scheme()
        && ua.host_str() == ub.host_str()
        && ua.port_or_known_default() == ub.port_or_known_default()
}

/// Strips any embedded `user:pass@` from a URL so UI prompts and HTTP headers never duplicate/leak credentials (`DAV-4`).
pub fn strip_userinfo(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Ok(mut parsed) = reqwest::Url::parse(trimmed) {
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        return parsed.as_str().trim_end_matches('/').to_string();
    }
    trimmed.to_string()
}

impl WebDavConfig {
    /// Normalized collection base URL ending with `/starmeter-devices` (no trailing slash, no embedded userinfo if explicit auth set).
    pub fn collection_url(&self) -> String {
        let base = if !self.username.is_empty() || !self.password.is_empty() {
            strip_userinfo(&self.url)
        } else {
            self.url.trim().trim_end_matches('/').to_string()
        };
        if base.ends_with(&format!("/{FOLDER}")) { base } else { format!("{base}/{FOLDER}") }
    }

    pub fn auth_header(&self) -> Option<String> {
        if self.username.is_empty() && self.password.is_empty() {
            return None;
        }
        let raw = format!("{}:{}", self.username, self.password);
        Some(format!("Basic {}", base64_encode(raw.as_bytes())))
    }

    /// Redacted host/path for UI display (properly parsed via `Url`, never leaks passwords with `@` or breaks Nextcloud paths).
    pub fn display_url(&self) -> String {
        let clean = strip_userinfo(&self.url);
        clean.strip_prefix("https://").or_else(|| clean.strip_prefix("http://")).unwrap_or(&clean).to_string()
    }
}

/// Returns true if a WebDAV sync is due right now (avoids building the 8-range payload when throttled, `DAV-4`).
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

pub fn config_path(state_dir: &Path) -> PathBuf {
    state_dir.join("keys").join("webdav.json")
}

pub fn cache_dir(cache_root: &Path) -> PathBuf {
    cache_root.join("webdav-devices")
}

pub fn state_cache_path(cache_root: &Path) -> PathBuf {
    cache_root.join("webdav-sync.json")
}

pub fn load_config(state_dir: &Path) -> Option<WebDavConfig> {
    let data = std::fs::read(config_path(state_dir)).ok()?;
    let obj = Json::parse(&data).ok()?.as_object()?.clone();
    let url = obj.get("url").and_then(Json::as_str)?.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    let username = obj.get("username").and_then(Json::as_str).unwrap_or("").to_string();
    let password = obj.get("password").and_then(Json::as_str).unwrap_or("").to_string();
    Some(WebDavConfig { url, username, password })
}

pub fn save_config(state_dir: &Path, cfg: &WebDavConfig) -> Result<(), String> {
    let url = cfg.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("WebDAV 地址需要以 http:// 或 https:// 开头".into());
    }
    let keys_dir = state_dir.join("keys");
    files::make_directory(&keys_dir, 0o700).map_err(|e| e.to_string())?;
    let payload = object! {
        "schema" => 1,
        "url" => url,
        "username" => cfg.username.as_str(),
        "password" => cfg.password.as_str(),
    };
    files::replace_atomically(
        &config_path(state_dir),
        Json::Object(payload).serialized().as_bytes(),
        ".webdav-",
        || Ok(()),
    )
    .map_err(|e| e.to_string())
}

pub fn clear_config(state_dir: &Path, cache_root: &Path) {
    let _ = std::fs::remove_file(config_path(state_dir));
    let _ = std::fs::remove_dir_all(cache_dir(cache_root));
    let _ = std::fs::remove_file(state_cache_path(cache_root));
}

pub fn load_sync_state(cache_root: &Path) -> Object {
    std::fs::read(state_cache_path(cache_root))
        .ok()
        .and_then(|d| Json::parse(&d).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn save_sync_state(cache_root: &Path, state: &Object) {
    let _ = files::make_directory(cache_root, 0o700);
    let _ = files::replace_atomically(
        &state_cache_path(cache_root),
        Json::Object(state.clone()).serialized().as_bytes(),
        ".webdav-state-",
        || Ok(()),
    );
}

fn build_headers(cfg: &WebDavConfig, extra: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    let mut headers = Vec::with_capacity(extra.len() + 2);
    if let Some(auth) = cfg.auth_header() {
        headers.push(("Authorization", auth));
    }
    headers.push(("User-Agent", format!("Starmeter/{}", crate::VERSION)));
    for (k, v) in extra {
        headers.push((*k, v.clone()));
    }
    headers
}

fn send_dav(
    cfg: &WebDavConfig,
    method: &str,
    url: &str,
    extra_headers: &[(&'static str, String)],
    body: Option<Vec<u8>>,
) -> Result<http::Response, String> {
    let direct = crate::host::local_address(url);
    http::send_explained(
        url,
        Request {
            method,
            headers: build_headers(cfg, extra_headers),
            body,
            timeout: HTTP_TIMEOUT_SECS,
            follow_redirects: false,
            direct,
            limit: MAX_DEVICE_BYTES,
        },
    )
    .map_err(|e| e.to_string())
}

fn status_error(action: &str, status: u16) -> String {
    match status {
        401 => "WebDAV 账号或应用密码不正确（HTTP 401）".into(),
        403 => "WebDAV 拒绝访问，请检查目录权限或应用密码（HTTP 403）".into(),
        404 => "WebDAV 目录不存在，请确认地址路径（HTTP 404）".into(),
        _ => format!("WebDAV {action} 失败（HTTP {status}）"),
    }
}

/// Verifies WebDAV reachability and credentials with `PROPFIND` (falling back to `OPTIONS`, and auto-creating
/// the target directory via `MKCOL` on 404 so brand-new Nutstore/NAS subfolders work on first try; `DEV-6`).
pub fn test_connection(cfg: &WebDavConfig) -> Result<(), String> {
    let base = cfg.url.trim().trim_end_matches('/');
    let probe_url = format!("{base}/");
    let propfind = send_dav(cfg, "PROPFIND", &probe_url, &[("Depth", "0".into())], None)?;
    if matches!(propfind.status, 200 | 204 | 207) {
        return Ok(());
    }
    if propfind.status == 404 {
        let mkcol = send_dav(cfg, "MKCOL", &probe_url, &[], None)?;
        if matches!(mkcol.status, 200 | 201 | 204 | 405) {
            return Ok(());
        }
        return Err(status_error("创建目录", mkcol.status));
    }
    if matches!(propfind.status, 405 | 501) {
        let opts = send_dav(cfg, "OPTIONS", &probe_url, &[], None)?;
        if (200..300).contains(&opts.status) {
            return Ok(());
        }
        return Err(status_error("连接测试", opts.status));
    }
    Err(status_error("连接测试", propfind.status))
}

/// Ensures `<base>/starmeter-devices/` collection exists.
fn ensure_collection(cfg: &WebDavConfig) -> Result<(), String> {
    let dir_url = format!("{}/", cfg.collection_url());
    let resp = send_dav(cfg, "MKCOL", &dir_url, &[], None)?;
    // 201 Created, 405 Method Not Allowed (already exists), 200/204/301/302 (already exists on some servers).
    if matches!(resp.status, 200 | 201 | 204 | 301 | 302 | 405) {
        return Ok(());
    }
    Err(status_error("创建目录", resp.status))
}

/// Extracts `.json` basenames from a WebDAV `PROPFIND` XML response body.
pub fn parse_propfind_json_files(xml: &str) -> Vec<String> {
    let lower = xml.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = 0usize;
    while cursor < lower.len() {
        let Some(open_rel) = lower[cursor..].find("href>") else { break };
        let open_pos = cursor + open_rel;
        // Verify this is an opening tag (`<href>` or `<d:href>`), not a closing tag (`</href>`).
        let before = &lower[..open_pos];
        let Some(lt) = before.rfind('<') else {
            cursor = open_pos + 5;
            continue;
        };
        let tag_inner = &lower[lt + 1..open_pos + 4];
        if tag_inner.starts_with('/') || !(tag_inner == "href" || tag_inner.ends_with(":href")) {
            cursor = open_pos + 5;
            continue;
        }
        let val_start = open_pos + 5;
        let Some(close_rel) = lower[val_start..].find("</") else { break };
        let raw_href = xml[val_start..val_start + close_rel].trim();
        cursor = val_start + close_rel + 2;

        let path_part = raw_href.split(['?', '#']).next().unwrap_or(raw_href).trim_end_matches('/');
        let Some(segment) = path_part.rsplit('/').next() else { continue };
        let decoded = percent_decode(segment);
        if decoded != MANIFEST_NAME && is_safe_device_filename(&decoded) && seen.insert(decoded.clone()) {
            found.push(decoded);
        }
    }
    found.sort();
    found
}

fn percent_encode_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Content hash of a device payload EXCLUDING volatile `updatedAt` and per-range `start`/`end` timestamps,
/// so unchanged usage truly skips PUT and lets peers hit HTTP 304 Not Modified (`DAV-3`).
pub fn stable_payload_digest(payload_bytes: &[u8]) -> String {
    if let Ok(Json::Object(mut obj)) = Json::parse(payload_bytes) {
        obj.remove("updatedAt");
        if let Some(ranges) = obj.get("ranges").and_then(Json::as_object) {
            let mut cleaned = Object::new();
            for (k, entry) in ranges.iter() {
                if let Some(entry_obj) = entry.as_object() {
                    let mut c = entry_obj.clone();
                    c.remove("start");
                    c.remove("end");
                    cleaned.insert(k.clone(), Json::Object(c));
                } else {
                    cleaned.insert(k.clone(), entry.clone());
                }
            }
            obj.insert("ranges", Json::Object(cleaned));
        }
        return py::sha256_hex(Json::Object(obj).serialized().as_bytes());
    }
    py::sha256_hex(payload_bytes)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3F) as usize] as char } else { '=' });
    }
    out
}

/// Lists remote device JSON filenames via `PROPFIND Depth: 1`, falling back to `_manifest.json` when the server
/// doesn't support `PROPFIND` directory listing.
fn list_remote_files(cfg: &WebDavConfig, my_file: &str) -> Result<Vec<String>, String> {
    let dir_url = format!("{}/", cfg.collection_url());
    let resp = send_dav(cfg, "PROPFIND", &dir_url, &[("Depth", "1".into())], None)?;
    if matches!(resp.status, 200 | 207) {
        let xml = String::from_utf8_lossy(&resp.body);
        return Ok(parse_propfind_json_files(&xml));
    }
    if matches!(resp.status, 405 | 501) {
        // Fallback: read and update `_manifest.json` containing the list of device filenames.
        // On transient HTTP/network/parse errors (anything other than 200 or 404), abort instead of overwriting remote manifest (`DAV-4`).
        let manifest_url = format!("{}/{MANIFEST_NAME}", cfg.collection_url());
        let mresp = send_dav(cfg, "GET", &manifest_url, &[], None)?;
        let mut names: Vec<String> = Vec::new();
        if mresp.status == 200 {
            let Ok(Json::Object(obj)) = Json::parse(&mresp.body) else {
                return Err("WebDAV 清单格式无效，已跳过覆盖".into());
            };
            if let Some(arr) = obj.get("files").and_then(Json::as_array) {
                for item in arr {
                    if let Some(s) = item.as_str()
                        && s != MANIFEST_NAME
                        && is_safe_device_filename(s)
                    {
                        names.push(s.to_string());
                    }
                }
            }
        } else if mresp.status != 404 {
            return Err(status_error("读取设备清单", mresp.status));
        }
        if !names.iter().any(|n| n == my_file) {
            names.push(my_file.to_string());
            names.sort();
            names.dedup();
            let body = Json::Object(object! {
                "schema" => 1,
                "files" => Json::Array(names.iter().map(|s| Json::from(s.as_str())).collect()),
            })
            .serialized();
            let _ = send_dav(
                cfg,
                "PUT",
                &manifest_url,
                &[("Content-Type", "application/json; charset=utf-8".into())],
                Some(body.into_bytes()),
            );
        }
        return Ok(names);
    }
    Err(status_error("读取目录", resp.status))
}

/// Pushes this computer's device snapshot to WebDAV and pulls other computers' snapshots into `<cache>/webdav-devices/`.
pub fn sync_now(runtime: &Runtime, payload_bytes: &[u8], force: bool) -> Result<usize, String> {
    let state_dir = Path::new(&runtime.state_dir);
    let cache_root = Path::new(&runtime.cache_dir);
    if !is_due(cache_root, force) {
        let sync_state = load_sync_state(cache_root);
        let cached = sync_state.get("remoteCount").and_then(Json::integer).unwrap_or(0).max(0) as usize;
        return Ok(cached);
    }
    // Serialize with `clear-webdav` so stopping WebDAV never races with an in-flight upload (`DAV-4`).
    let Some(res) = runtime.with_lock("webdav-sync.lock", force, || {
        let Some(cfg) = load_config(state_dir) else {
            return Ok(0);
        };
        let mut sync_state = load_sync_state(cache_root);
        let current_now = now();
        if !force
            && let Some(last) = sync_state.get("lastSyncAt").and_then(Json::number)
            && current_now - last >= 0.0
            && current_now - last < SYNC_INTERVAL_SECS
        {
            let cached = sync_state.get("remoteCount").and_then(Json::integer).unwrap_or(0).max(0) as usize;
            return Ok(cached);
        }

        let result = (|| -> Result<usize, String> {
            let collection = cfg.collection_url();
            if sync_state.get("mkcolUrl").and_then(Json::as_str) != Some(collection.as_str()) {
                ensure_collection(&cfg)?;
                sync_state.insert("mkcolUrl", collection.as_str());
            }
            let my_id = runtime.device_id();
            let my_file = format!("{my_id}.json");
            let digest = stable_payload_digest(payload_bytes);
            let prev_digest = sync_state.get("lastPutHash").and_then(Json::as_str).unwrap_or("");
            let last_put_at = sync_state.get("lastPutAt").and_then(Json::number).unwrap_or(0.0);
            let keepalive_due = current_now - last_put_at >= KEEPALIVE_PUT_SECS;

            // Upload failure does not block pulling other machines (`DAV-4`).
            let mut upload_err: Option<String> = None;
            if force || digest != prev_digest || keepalive_due {
                let put_url = format!("{}/{}", collection, percent_encode_segment(&my_file));
                let put_headers = [("Content-Type", "application/json; charset=utf-8".into())];
                let first_put = send_dav(&cfg, "PUT", &put_url, &put_headers, Some(payload_bytes.to_vec()));
                // If the remote `starmeter-devices/` collection was deleted externally while `mkcolUrl` was cached,
                // recreate it and retry PUT once (`DEV-6`).
                let final_put = match first_put {
                    Ok(resp) if matches!(resp.status, 404 | 409) => {
                        sync_state.remove("mkcolUrl");
                        if ensure_collection(&cfg).is_ok() {
                            sync_state.insert("mkcolUrl", collection.as_str());
                            send_dav(&cfg, "PUT", &put_url, &put_headers, Some(payload_bytes.to_vec()))
                        } else {
                            Ok(resp)
                        }
                    }
                    other => other,
                };
                match final_put {
                    Ok(resp) if (200..300).contains(&resp.status) => {
                        sync_state.insert("lastPutHash", digest);
                        sync_state.insert("lastPutAt", current_now);
                    }
                    Ok(resp) => upload_err = Some(status_error("上传本机数据", resp.status)),
                    Err(err) => upload_err = Some(err),
                }
            }

            let remote_files = list_remote_files(&cfg, &my_file)?;
            let mirror = cache_dir(cache_root);
            let _ = files::make_directory(&mirror, 0o700);
            let mut prev_etags: HashMap<String, String> = sync_state
                .get("etags")
                .and_then(Json::as_object)
                .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
                .unwrap_or_default();
            let mut next_etags = Object::new();
            let mut active_files = HashSet::new();
            let mut count = 0usize;

            for file in remote_files {
                if file == my_file || !is_safe_device_filename(&file) {
                    continue;
                }
                let local_copy = mirror.join(&file);
                if local_copy.parent() != Some(mirror.as_path()) {
                    continue;
                }
                let mut headers = Vec::new();
                if local_copy.is_file()
                    && let Some(etag) = prev_etags.get(&file)
                {
                    headers.push(("If-None-Match", etag.clone()));
                }
                let file_url = format!("{}/{}", collection, percent_encode_segment(&file));
                let resp = match send_dav(&cfg, "GET", &file_url, &headers, None) {
                    Ok(r) => r,
                    Err(_) => {
                        if local_copy.is_file() {
                            active_files.insert(file.clone());
                            count += 1;
                        }
                        continue;
                    }
                };
                if resp.status == 304 {
                    active_files.insert(file.clone());
                    if let Some(etag) = prev_etags.remove(&file) {
                        next_etags.insert(file, etag);
                    }
                    count += 1;
                } else if resp.status == 200
                    && let Ok(Json::Object(parsed)) = Json::parse(&resp.body)
                    && parsed.get("schema") == Some(&Json::Int(1))
                    && parsed.get("ranges").and_then(Json::as_object).is_some()
                {
                    active_files.insert(file.clone());
                    let _ = files::replace_atomically(&local_copy, &resp.body, ".dav-", || Ok(()));
                    if let Some(etag) = resp.header("etag") {
                        next_etags.insert(file, etag);
                    }
                    count += 1;
                }
                // Only record `file` as active once GET succeeds (200/304) or hits a transient transport error;
                // a 404/410 from a deleted peer in `_manifest.json` is immediately pruned (`DAV-4`).
            }

            // Prune deleted remote devices from local cache mirror.
            if let Ok(entries) = std::fs::read_dir(&mirror) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.ends_with(".json") && !active_files.contains(&name) {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }

            sync_state.insert("etags", Json::Object(next_etags));
            sync_state.insert("remoteCount", count as i64);
            if let Some(err) = upload_err {
                return Err(err);
            }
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

/// Deletes this computer's file on WebDAV when the user stops WebDAV sync, returning an error if unreachable (`DAV-4`).
pub fn delete_remote_device(state_dir: &Path, device_id: &str) -> Result<(), String> {
    let Some(cfg) = load_config(state_dir) else { return Ok(()) };
    let url = format!("{}/{device_id}.json", cfg.collection_url());
    let resp = send_dav(&cfg, "DELETE", &url, &[], None)?;
    if matches!(resp.status, 200 | 202 | 204 | 404 | 410) {
        Ok(())
    } else {
        Err(status_error("删除远端文件", resp.status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn parses_propfind_xml_case_insensitively_and_decodes_hrefs() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <D:multistatus xmlns:D="DAV:">
          <D:response><D:href>/dav/starmeter/starmeter-devices/</D:href></D:response>
          <D:response><D:href>/dav/starmeter/starmeter-devices/a1b2c3d4e5f60708.json</D:href></D:response>
          <d:response><d:href>https://dav.example.com/starmeter-devices/1122334455667788.json?v=1</d:href></d:response>
          <D:response><D:href>/dav/starmeter/starmeter-devices/_manifest.json</D:href></D:response>
          <D:response><D:href>/dav/starmeter/starmeter-devices/.hidden.json</D:href></D:response>
          <D:response><D:href>/dav/starmeter/starmeter-devices/notes.txt</D:href></D:response>
        </D:multistatus>"#;
        assert_eq!(parse_propfind_json_files(xml), vec!["1122334455667788.json", "a1b2c3d4e5f60708.json"]);
    }

    #[test]
    fn config_roundtrip_and_redacted_display_url() {
        let dir = std::env::temp_dir().join(format!("starmeter-webdav-cfg-{}", crate::runtime::random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = WebDavConfig {
            url: "https://dav.jianguoyun.com/dav/starmeter/".into(),
            username: "alice@example.com".into(),
            password: "app-secret-password".into(),
        };
        save_config(&dir, &cfg).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(config_path(&dir)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let loaded = load_config(&dir).unwrap();
        assert_eq!(loaded.collection_url(), "https://dav.jianguoyun.com/dav/starmeter/starmeter-devices");
        assert_eq!(loaded.display_url(), "dav.jianguoyun.com/dav/starmeter");
        assert!(!loaded.display_url().contains("app-secret-password"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_webdav_server_roundtrip_put_propfind_etag_and_merge() {
        type MockStore = Arc<Mutex<HashMap<String, (Vec<u8>, String)>>>;
        let store: MockStore = Arc::new(Mutex::new(HashMap::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let store_bg = store.clone();
        let stop_bg = stop.clone();

        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_bg.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                    continue;
                }
                let parts: Vec<&str> = req_line.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let (method, path) = (parts[0].to_string(), parts[1].to_string());
                let mut content_len = 0usize;
                let mut if_none_match = String::new();
                let mut auth = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        let kl = k.trim().to_ascii_lowercase();
                        let val = v.trim();
                        if kl == "content-length" {
                            content_len = val.parse().unwrap_or(0);
                        } else if kl == "if-none-match" {
                            if_none_match = val.to_string();
                        } else if kl == "authorization" {
                            auth = val.to_string();
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let expected_auth = format!("Basic {}", base64_encode(b"user:pass"));
                if auth != expected_auth {
                    let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
                    continue;
                }
                let mut map = store_bg.lock().unwrap();
                match method.as_str() {
                    "MKCOL" => {
                        let _ = stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n");
                    }
                    "PUT" => {
                        let name = path.rsplit('/').next().unwrap_or("").to_string();
                        let etag = format!("\"{}\"", &py::sha256_hex(&body)[..8]);
                        map.insert(name, (body, etag));
                        let _ = stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n");
                    }
                    "PROPFIND" => {
                        let mut xml = String::from(r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">"#);
                        for name in map.keys() {
                            xml.push_str(&format!(
                                "<D:response><D:href>/dav/starmeter-devices/{name}</D:href></D:response>"
                            ));
                        }
                        xml.push_str("</D:multistatus>");
                        let hdr = format!(
                            "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\n\r\n",
                            xml.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(xml.as_bytes());
                    }
                    "GET" => {
                        let name = path.rsplit('/').next().unwrap_or("");
                        if let Some((data, etag)) = map.get(name) {
                            if !if_none_match.is_empty() && if_none_match == *etag {
                                let _ = stream.write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\n\r\n");
                            } else {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                                    data.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                let _ = stream.write_all(data);
                            }
                        } else {
                            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                        }
                    }
                    "DELETE" => {
                        let name = path.rsplit('/').next().unwrap_or("");
                        map.remove(name);
                        let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
                    }
                    _ => {
                        let _ = stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n");
                    }
                }
            }
        });

        let base = std::env::temp_dir().join(format!("starmeter-webdav-e2e-{}", crate::runtime::random_hex(8)));
        let url = format!("http://127.0.0.1:{port}/dav");
        let cfg = WebDavConfig { url: url.clone(), username: "user".into(), password: "pass".into() };
        assert!(test_connection(&cfg).is_ok());

        let bad_cfg = WebDavConfig { url, username: "user".into(), password: "wrong".into() };
        assert!(test_connection(&bad_cfg).unwrap_err().contains("401"));

        let make_rt = |tag: &str, name: &str| {
            let state = base.join(format!("{tag}-state"));
            let cache = base.join(format!("{tag}-cache"));
            std::fs::create_dir_all(&state).unwrap();
            std::fs::create_dir_all(&cache).unwrap();
            save_config(&state, &cfg).unwrap();
            let mut prefs = crate::preferences::defaults();
            prefs.insert("visible", Json::from(vec!["summary".to_string(), "claude".to_string()]));
            prefs.insert("deviceName", name);
            std::fs::write(state.join("preferences.json"), Json::Object(prefs).serialized()).unwrap();
            let mut env = HashMap::new();
            env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
            env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
            Runtime::new(env, "starmeter")
        };
        let a = make_rt("a", "MacBook");
        let b = make_rt("b", "Linux Workstation");
        let moment = now();
        let write_today = |rt: &Runtime, tokens: i64| {
            let payload = object! {
                "range" => "today", "start" => moment - 600.0, "end" => moment,
                "claude" => object! {
                    "summary" => object! { "totalTokens" => tokens, "requests" => 1, "estimatedCostUsd" => 0.5, "coverageRatio" => 1.0 },
                    "models" => Json::Array(vec![]), "days" => Json::Array(vec![]), "hours" => Json::Array(vec![]),
                },
            };
            let rec = object! { "schema" => 1, "fetchedAt" => moment, "day" => crate::runtime::today(), "payload" => payload };
            rt.write_json_cache(&rt.cache_path(&rt.range_cache_name(Some("today"))), &Json::Object(rec));
        };
        write_today(&a, 120);
        write_today(&b, 380);

        // Both push & pull via WebDAV!
        assert!(a.publish_device(true));
        assert!(b.publish_device(true));
        // Second sync on A pulls B's newly uploaded file, and a 3rd sync hits 304 Not Modified!
        assert!(a.publish_device(true));
        assert_eq!(a.other_devices().len(), 1);
        assert_eq!(a.other_devices()[0].get("name").and_then(Json::as_str), Some("Linux Workstation"));
        let merged = a.with_devices("today", a.read_cache(&a.range_cache_name(Some("today"))));
        let total = merged
            .get("payload")
            .and_then(|p| p.get("claude"))
            .and_then(|c| c.get("summary"))
            .and_then(|s| s.get("totalTokens"))
            .and_then(Json::integer);
        assert_eq!(total, Some(500));

        // 304 ETag pass succeeds cleanly.
        assert!(a.publish_device(true));
        assert_eq!(a.other_devices().len(), 1);

        // Deleting B removes it on next sync of A.
        let _ = delete_remote_device(Path::new(&b.state_dir), &b.device_id());
        assert!(a.publish_device(true));
        assert_eq!(a.other_devices().len(), 0);

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn security_filename_validation_origin_match_and_stable_digest() {
        // DAV-1: reject Windows traversal, drive letters, slashes, and dotfiles.
        assert!(is_safe_device_filename("a1b2c3d4e5f60708.json"));
        assert!(!is_safe_device_filename("..\\..\\keys\\webdav.json"));
        assert!(!is_safe_device_filename("C:x.json"));
        assert!(!is_safe_device_filename(".hidden.json"));
        assert!(!is_safe_device_filename("../escape.json"));

        // DAV-2: same_origin requires matching scheme, host, and port.
        assert!(same_origin("https://dav.jianguoyun.com/dav/a", "https://dav.jianguoyun.com:443/dav/b"));
        assert!(!same_origin("https://dav.jianguoyun.com/dav", "http://192.168.1.5:5244/dav"));
        assert!(!same_origin("https://a.example.com/dav", "https://b.example.com/dav"));

        // DAV-3: stable_payload_digest ignores volatile updatedAt AND per-range start/end while detecting usage changes.
        let p1 = Json::Object(object! {
            "schema" => 1,
            "updatedAt" => 1000.0,
            "ranges" => object! {
                "today" => object! { "start" => 100.0, "end" => 1000.0, "day" => "2026-12-02", "sources" => object! { "claude" => object! { "summary" => object! { "totalTokens" => 50 } } } },
                "24h" => object! { "start" => 500.0, "end" => 1000.0, "day" => Json::Null, "sources" => object! {} },
            },
        })
        .serialized();
        let p2 = Json::Object(object! {
            "schema" => 1,
            "updatedAt" => 1600.0,
            "ranges" => object! {
                "today" => object! { "start" => 100.0, "end" => 1600.0, "day" => "2026-12-02", "sources" => object! { "claude" => object! { "summary" => object! { "totalTokens" => 50 } } } },
                "24h" => object! { "start" => 1100.0, "end" => 1600.0, "day" => Json::Null, "sources" => object! {} },
            },
        })
        .serialized();
        let p3 = Json::Object(object! {
            "schema" => 1,
            "updatedAt" => 1600.0,
            "ranges" => object! {
                "today" => object! { "start" => 100.0, "end" => 1600.0, "day" => "2026-12-02", "sources" => object! { "claude" => object! { "summary" => object! { "totalTokens" => 99 } } } },
                "24h" => object! { "start" => 1100.0, "end" => 1600.0, "day" => Json::Null, "sources" => object! {} },
            },
        })
        .serialized();
        assert_eq!(stable_payload_digest(p1.as_bytes()), stable_payload_digest(p2.as_bytes()));
        assert_ne!(stable_payload_digest(p1.as_bytes()), stable_payload_digest(p3.as_bytes()));

        // DAV-4: display_url preserves Nextcloud email paths & strips passwords containing '@'.
        let cfg = WebDavConfig {
            url: "https://user:p@ss@cloud.example.com/remote.php/dav/files/me@example.com/starmeter".into(),
            username: String::new(),
            password: String::new(),
        };
        assert_eq!(cfg.display_url(), "cloud.example.com/remote.php/dav/files/me@example.com/starmeter");
    }
}
