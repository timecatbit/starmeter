//! Starmeter Hub: self-hosted lightweight multi-machine aggregation server (Komari-style probe receiver + Web UI).
//!
//! Runs as a single dependency-free binary backed by SQLite (`hub.sqlite3`):
//! - Agents (macOS/Windows/Linux desktop Starmeter or headless Linux `starmeter agent`) push periodic heartbeats
//!   (`POST /api/v1/heartbeat`) and sanitized range usage (`POST /api/v1/usage`) with `Authorization: Bearer <AGENT_TOKEN>`,
//!   and desktop clients sync raw device payloads via `GET /api/v1/devices` using the same agent key.
//! - Users open the embedded midnight Web dashboard (`GET /`) directly without an API key by default (Komari style);
//!   operators who want a web password can optionally set `STARMETER_HUB_VIEW_TOKEN` / `--view-token`.

mod live;
mod store;
mod assets {
    include!(concat!(env!("OUT_DIR"), "/embedded_assets.rs"));
}

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use live::{HeartbeatPacket, LiveState, TodaySummary};
use starmeter_core::devices::is_safe_device_id;
use starmeter_core::files;
use starmeter_core::json::Json;
use starmeter_core::object;
use starmeter_core::runtime::{self, now};
use starmeter_core::webdav::stable_payload_digest;
use store::{HeartbeatInput, HubStore, UsageInput};

const FALLBACK_HTML: &str = "<!doctype html><head><meta charset=\"utf-8\"><title>Starmeter Hub</title>\
<meta name=\"apple-mobile-web-app-title\" content=\"Starmeter Hub\" />\
<meta name=\"starmeter-hub\" content=\"1\" />\
<link rel=\"manifest\" href=\"/manifest.webmanifest\" /></head>\
<body style=\"font-family:system-ui;background:#0a1236;color:#e8eeff;padding:48px;max-width:600px;margin:auto\">\
<h1>Starmeter Hub</h1>\
<p>The unified Starmeter Web UI was not bundled into this binary. Build the frontend first \
(<code>npm --prefix app run build</code>) and rebuild <code>starmeter-hub</code>, or use the official Docker image \
<code>ghcr.io/timecatbit/starmeter-hub:latest</code>.</p></body>";

const HUB_MANIFEST_JSON: &str = r##"{
  "name": "Starmeter Hub",
  "short_name": "Starmeter Hub",
  "id": "/",
  "start_url": "/",
  "scope": "/",
  "display": "standalone",
  "background_color": "#050A24",
  "theme_color": "#1F3A7A",
  "description": "多台电脑的 AI 用量与实时状态",
  "icons": [
    { "src": "/icon-192.png", "sizes": "192x192", "type": "image/png", "purpose": "any" },
    { "src": "/icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any" },
    { "src": "/icon-maskable-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" }
  ]
}"##;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 4 << 20;
const MAX_CONCURRENT_CONNS: usize = 128;
const TOTAL_HEADER_DEADLINE: Duration = Duration::from_secs(5);
const TOTAL_READ_DEADLINE: Duration = Duration::from_secs(10);
const TOTAL_WRITE_DEADLINE: Duration = Duration::from_secs(10);
/// The longest a heartbeat asking to wait (`wait`) is held for someone to open 实时, and how many are held at once,
/// one a device; past either it is answered at once, as before.
const MAX_HOLD_SECS: u64 = 20;
const MAX_HELD: usize = 48;

struct ServerState {
    store: HubStore,
    live: Mutex<LiveState>,
    /// Woken when someone watches (实时 or a device's page): a held heartbeat goes live at once.
    live_wake: std::sync::Condvar,
    agent_token: String,
    view_token: Option<String>,
}

/// Keeps a heartbeat's answer until someone watches the device or its usual interval is nearly up: a device then goes
/// live the moment 实时 opens, not at its next heartbeat. Answered with the usual interval, which the device counts
/// from when it sent, so its pace stays the same.
/// A newer heartbeat from the same device, or its removal, answers the held one at once with its usual reply: a
/// device holds one at most, and an answer meant for an older heartbeat never tells it anything (R15-15).
fn hold_for_live(
    state: &ServerState,
    device_id: &str,
    token: u64,
    reply: live::HeartbeatReply,
) -> live::HeartbeatReply {
    let hold = Duration::from_secs(reply.next.min(MAX_HOLD_SECS).saturating_sub(1));
    if hold.is_zero() {
        return reply;
    }
    let until = Instant::now() + hold;
    let mut guard = state.live.lock().expect("the live lock");
    if !guard.begin_hold(device_id, token, MAX_HELD) {
        return reply;
    }
    let answer = loop {
        if !guard.holding(device_id, token) {
            break reply;
        }
        if let Some(live) = guard.live_now(device_id, now()) {
            break live;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break reply;
        }
        guard = state.live_wake.wait_timeout(guard, left).expect("the live lock").0;
    };
    guard.end_hold(device_id, token);
    answer
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenSource {
    EnvOrFlag,
    Generated,
    SavedFile,
}

/// Persists an auto-generated token in `<data_dir>/<filename>` (0600) so container/process restarts keep the
/// same key instead of breaking agents or browsers (`HUB-3`, `HUB-9`, `HUB-14`, `HUB-21`).
fn load_or_create_token_file(data_dir: &Path, filename: &str) -> Result<(String, TokenSource), String> {
    files::make_directory(data_dir, 0o700).map_err(|e| e.to_string())?;
    let path = data_dir.join(filename);
    if let Ok(raw) = std::fs::read_to_string(&path) {
        let tok = raw.trim();
        if tok.len() >= 16 {
            return Ok((tok.to_string(), TokenSource::SavedFile));
        }
    }
    let tok = runtime::random_hex(24);
    files::replace_atomically(&path, format!("{tok}\n").as_bytes(), ".token-", || Ok(())).map_err(|e| e.to_string())?;
    Ok((tok, TokenSource::Generated))
}

#[derive(Clone)]
struct Config {
    listen: String,
    data_dir: PathBuf,
    agent_token: String,
    agent_source: TokenSource,
    view_token: Option<String>,
    view_source: Option<TokenSource>,
    heartbeat_secs: u64,
    live_interval_secs: u64,
}

fn parse_u64_env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(default)
}

fn clamp_heartbeat(v: u64) -> u64 {
    v.clamp(5, 60)
}

fn clamp_live_interval(v: u64) -> u64 {
    if v == 0 { 0 } else { v.clamp(1, 30) }
}

fn parse_args() -> Result<Option<Config>, String> {
    let mut listen = std::env::var("STARMETER_HUB_LISTEN").unwrap_or_else(|_| "0.0.0.0:9870".into());
    let mut data_dir =
        PathBuf::from(std::env::var("STARMETER_HUB_DATA").unwrap_or_else(|_| "./starmeter-hub-data".into()));
    let mut agent_token = std::env::var("STARMETER_HUB_AGENT_TOKEN").unwrap_or_default();
    let mut view_token = std::env::var("STARMETER_HUB_VIEW_TOKEN").ok().filter(|s| !s.trim().is_empty());
    let mut heartbeat_secs = parse_u64_env("STARMETER_HUB_HEARTBEAT", 10);
    let mut live_interval_secs = parse_u64_env("STARMETER_HUB_LIVE_INTERVAL", 2);

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "starmeter-hub {} — self-hosted multi-machine aggregation server\n\n\
                     Options:\n  \
                       --listen <HOST:PORT>       Listen address (default: 0.0.0.0:9870, env: STARMETER_HUB_LISTEN)\n  \
                       --data <DIR>               SQLite data directory (default: ./starmeter-hub-data, env: STARMETER_HUB_DATA)\n  \
                       --agent-token <TOKEN>      Token devices use to upload (auto-generated if unset, env: STARMETER_HUB_AGENT_TOKEN)\n  \
                       --view-token <TOKEN>       Optional password for web dashboard (open by default, env: STARMETER_HUB_VIEW_TOKEN)\n  \
                       --heartbeat <SECS>         Default device heartbeat interval 5-60s (default: 10, env: STARMETER_HUB_HEARTBEAT)\n  \
                       --live-interval <SECS>     Live mode heartbeat interval, 0 disables live (default: 2, env: STARMETER_HUB_LIVE_INTERVAL)\n  \
                       -V, --version              Print version",
                    starmeter_core::VERSION
                );
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("starmeter-hub {}", starmeter_core::VERSION);
                return Ok(None);
            }
            "--listen" => listen = args.next().ok_or("--listen needs a value")?,
            "--data" => data_dir = PathBuf::from(args.next().ok_or("--data needs a value")?),
            "--agent-token" => agent_token = args.next().ok_or("--agent-token needs a value")?,
            "--view-token" => {
                let tok = args.next().ok_or("--view-token needs a value")?;
                view_token = if tok.trim().is_empty() { None } else { Some(tok) };
            }
            "--heartbeat" => {
                let raw = args.next().ok_or("--heartbeat needs a value")?;
                heartbeat_secs = raw.trim().parse().map_err(|_| format!("invalid --heartbeat: {raw}"))?;
            }
            "--live-interval" => {
                let raw = args.next().ok_or("--live-interval needs a value")?;
                live_interval_secs = raw.trim().parse().map_err(|_| format!("invalid --live-interval: {raw}"))?;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let agent_source = if agent_token.trim().is_empty() {
        let (tok, src) = load_or_create_token_file(&data_dir, "agent-token")?;
        agent_token = tok;
        src
    } else {
        agent_token = agent_token.trim().to_string();
        TokenSource::EnvOrFlag
    };
    let view_source = if let Some(tok) = &mut view_token {
        *tok = tok.trim().to_string();
        Some(TokenSource::EnvOrFlag)
    } else {
        None
    };
    Ok(Some(Config {
        listen,
        data_dir,
        agent_token,
        agent_source,
        view_token,
        view_source,
        heartbeat_secs: clamp_heartbeat(heartbeat_secs),
        live_interval_secs: clamp_live_interval(live_interval_secs),
    }))
}

struct RequestHead {
    method: String,
    path: String,
    query: String,
    auth_token: Option<String>,
    if_none_match: Option<String>,
    content_len: usize,
    buffered_body: Vec<u8>,
}

enum HeadError {
    Closed,
    BadRequest,
    HeadersTooLarge,
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(v);
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    for i in 0..buf.len() {
        if i + 4 <= buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, i + 4));
        }
        if i + 2 <= buf.len() && &buf[i..i + 2] == b"\n\n" {
            return Some((i, i + 2));
        }
    }
    None
}

/// Reads request line + headers with strict byte limit (`MAX_HEADER_BYTES`) and overall deadline (`HUB-1`, `HUB-2`).
fn read_request_head(stream: &mut TcpStream, deadline: Instant) -> Result<RequestHead, HeadError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let (header_end, body_start) = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HeadError::HeadersTooLarge);
        }
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return Err(HeadError::Closed);
        };
        let _ = stream.set_read_timeout(Some(rem));
        let max_read = (MAX_HEADER_BYTES - buf.len()).min(chunk.len());
        match stream.read(&mut chunk[..max_read]) {
            Ok(0) => return Err(HeadError::Closed),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return Err(HeadError::Closed),
        }
    };

    let head_str = std::str::from_utf8(&buf[..header_end]).map_err(|_| HeadError::BadRequest)?;
    let mut lines = head_str.lines();
    let request_line = lines.next().ok_or(HeadError::BadRequest)?;
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Err(HeadError::BadRequest);
    }
    let method = parts[0].to_string();
    let (path, query) = match parts[1].split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (parts[1].to_string(), String::new()),
    };

    let mut content_len = 0usize;
    let mut auth_token = None;
    let mut if_none_match = None;
    let mut header_count = 0usize;
    for line in lines {
        if line.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > 64 {
            return Err(HeadError::HeadersTooLarge);
        }
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if kl == "content-length" {
                content_len = val.parse().map_err(|_| HeadError::BadRequest)?;
            } else if kl == "authorization"
                && let Some(tok) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer "))
            {
                auth_token = Some(tok.trim().to_string());
            } else if kl == "x-starmeter-token" && auth_token.is_none() {
                auth_token = Some(percent_decode(val.trim()));
            } else if kl == "if-none-match" {
                if_none_match = Some(val.to_string());
            }
        }
    }

    let buffered_body = buf[body_start..].to_vec();
    Ok(RequestHead { method, path, query, auth_token, if_none_match, content_len, buffered_body })
}

/// Reads the remainder of an already-authenticated request body within the overall deadline (`HUB-1`, `HUB-2`, `HUB-9`).
fn read_request_body(stream: &mut TcpStream, head: &RequestHead, deadline: Instant) -> Result<Vec<u8>, u16> {
    if head.content_len > MAX_BODY_BYTES {
        return Err(413);
    }
    if head.content_len == 0 {
        return Ok(Vec::new());
    }
    let mut body = Vec::with_capacity(head.content_len);
    let initial = head.buffered_body.len().min(head.content_len);
    body.extend_from_slice(&head.buffered_body[..initial]);
    let mut buf = [0u8; 8192];
    while body.len() < head.content_len {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return Err(408);
        };
        let _ = stream.set_read_timeout(Some(rem));
        let want = (head.content_len - body.len()).min(buf.len());
        match stream.read(&mut buf[..want]) {
            Ok(0) => return Err(400),
            Ok(n) => body.extend_from_slice(&buf[..n]),
            Err(_) => return Err(408),
        }
    }
    Ok(body)
}

fn has_non_finite(value: &Json) -> bool {
    match value {
        Json::Double(v) => !v.is_finite(),
        Json::Array(arr) => arr.iter().any(has_non_finite),
        Json::Object(obj) => obj.iter().any(|(_, v)| has_non_finite(v)),
        _ => false,
    }
}

/// Writes all bytes before `deadline`, adjusting the socket write timeout on every chunk so slow readers of
/// large static assets (e.g. bundled fonts) cannot stall worker slots past `TOTAL_WRITE_DEADLINE` (`HUB-21`).
fn write_all_with_deadline(stream: &mut TcpStream, mut data: &[u8], deadline: Instant) -> bool {
    while !data.is_empty() {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        let _ = stream.set_write_timeout(Some(rem));
        match stream.write(data) {
            Ok(0) => return false,
            Ok(n) => data = &data[n..],
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    true
}

fn write_response_with_cache(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    cache_control: &str,
    body: &[u8],
) {
    let deadline = Instant::now() + TOTAL_WRITE_DEADLINE;
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache_control}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if write_all_with_deadline(stream, header.as_bytes(), deadline) {
        let _ = write_all_with_deadline(stream, body, deadline);
    }
    let _ = stream.flush();
}

fn write_response(stream: &mut TcpStream, status: u16, reason: &str, content_type: &str, body: &[u8]) {
    write_response_with_cache(stream, status, reason, content_type, "no-store", body);
}

fn hub_index_html(raw: &str) -> String {
    let titled = raw
        .replace(
            "<meta name=\"apple-mobile-web-app-title\" content=\"Starmeter\" />",
            "<meta name=\"apple-mobile-web-app-title\" content=\"Starmeter Hub\" />",
        )
        .replace(
            "<meta name=\"apple-mobile-web-app-title\" content=\"Starmeter\">",
            "<meta name=\"apple-mobile-web-app-title\" content=\"Starmeter Hub\">",
        );
    let inject = "    <meta name=\"starmeter-hub\" content=\"1\" />\n    <link rel=\"manifest\" href=\"/manifest.webmanifest\" />\n  </head>";
    if titled.contains("</head>") {
        titled.replacen("</head>", inject, 1)
    } else {
        format!(
            "<meta name=\"starmeter-hub\" content=\"1\" />\n<link rel=\"manifest\" href=\"/manifest.webmanifest\" />\n{titled}"
        )
    }
}

fn serve_index(stream: &mut TcpStream) {
    let html = match assets::ui_asset("/index.html") {
        Some((_, bytes)) => hub_index_html(&String::from_utf8_lossy(bytes)),
        None => FALLBACK_HTML.to_string(),
    };
    write_response_with_cache(stream, 200, "OK", "text/html; charset=utf-8", "no-cache", html.as_bytes());
}

fn write_json(stream: &mut TcpStream, status: u16, reason: &str, value: &Json) {
    let text = value.serialized();
    write_response(stream, status, reason, "application/json; charset=utf-8", text.as_bytes());
}

fn write_json_etag(stream: &mut TcpStream, etag: &str, value: &Json) {
    let text = value.serialized();
    let body = text.as_bytes();
    let deadline = Instant::now() + TOTAL_WRITE_DEADLINE;
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nETag: {etag}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if write_all_with_deadline(stream, header.as_bytes(), deadline) {
        let _ = write_all_with_deadline(stream, body, deadline);
    }
    let _ = stream.flush();
}

fn write_not_modified(stream: &mut TcpStream, etag: &str) {
    let deadline = Instant::now() + TOTAL_WRITE_DEADLINE;
    let header = format!(
        "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
    );
    let _ = write_all_with_deadline(stream, header.as_bytes(), deadline);
    let _ = stream.flush();
}

/// Changes with every start of the Hub: its usage version counts from 1 again after a restart, so a statistics tag
/// from before one could match a different snapshot and answer 304 with stale figures (UX-24).
fn boot_id() -> &'static str {
    static BOOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BOOT.get_or_init(|| format!("{:x}", (now() * 1000.0) as u64))
}

fn etag_matches(header: Option<&str>, etag: &str) -> bool {
    let Some(raw) = header else { return false };
    raw.split(',').any(|part| {
        let candidate = part.trim().trim_start_matches("W/");
        candidate == etag || candidate == "*"
    })
}

fn has_agent_auth(state: &ServerState, head: &RequestHead) -> bool {
    head.auth_token.as_deref().is_some_and(|tok| constant_time_eq(tok, &state.agent_token))
}

/// Web dashboard viewing is open by default (like Komari) so opening the Hub URL shows the dashboard directly;
/// if the operator explicitly sets `STARMETER_HUB_VIEW_TOKEN` / `--view-token`, viewing requires that password (or `agent_token`).
fn has_view_auth(state: &ServerState, head: &RequestHead) -> bool {
    let Some(expected) = state.view_token.as_deref() else {
        return true;
    };
    if has_agent_auth(state, head) {
        return true;
    }
    head.auth_token.as_deref().is_some_and(|tok| constant_time_eq(tok, expected))
}

fn handle(state: &ServerState, mut stream: TcpStream) {
    let header_deadline = Instant::now() + TOTAL_HEADER_DEADLINE;
    let deadline = Instant::now() + TOTAL_READ_DEADLINE;
    let _ = stream.set_write_timeout(Some(TOTAL_WRITE_DEADLINE));
    let head = match read_request_head(&mut stream, header_deadline) {
        Ok(h) => h,
        Err(HeadError::Closed) => return,
        Err(HeadError::BadRequest) => {
            write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "bad request" }));
            return;
        }
        Err(HeadError::HeadersTooLarge) => {
            write_json(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                &Json::Object(object! { "error" => "headers too large" }),
            );
            return;
        }
    };

    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            serve_index(&mut stream);
        }
        ("GET", "/manifest.webmanifest") => {
            write_response_with_cache(
                &mut stream,
                200,
                "OK",
                "application/manifest+json; charset=utf-8",
                "public, max-age=3600",
                HUB_MANIFEST_JSON.as_bytes(),
            );
        }
        ("GET", "/healthz") => {
            write_json(
                &mut stream,
                200,
                "OK",
                &Json::Object(object! { "ok" => true, "version" => starmeter_core::VERSION }),
            );
        }
        ("POST", "/api/v1/auth/check") => {
            if !has_agent_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            write_json(
                &mut stream,
                200,
                "OK",
                &Json::Object(object! { "ok" => true, "version" => starmeter_core::VERSION }),
            );
        }
        ("POST", "/api/v1/heartbeat") => {
            if !has_agent_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let body = match read_request_body(&mut stream, &head, deadline) {
                Ok(b) => b,
                Err(413) => {
                    write_json(
                        &mut stream,
                        413,
                        "Payload Too Large",
                        &Json::Object(object! { "error" => "payload too large" }),
                    );
                    return;
                }
                Err(_) => {
                    write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid body" }));
                    return;
                }
            };
            let Ok(parsed) = Json::parse(&body) else {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid json" }));
                return;
            };
            if has_non_finite(&parsed) {
                write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &Json::Object(object! { "error" => "non-finite number rejected" }),
                );
                return;
            }
            let Some(obj) = parsed.as_object() else {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid json" }));
                return;
            };
            let device_id = obj.get("device").and_then(Json::as_str).unwrap_or("").trim().to_string();
            if !is_safe_device_id(&device_id) {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid device id" }));
                return;
            }
            let rate = obj.get("outputRate").and_then(Json::number).unwrap_or(0.0);
            let name: String = obj.get("name").and_then(Json::as_str).unwrap_or(&device_id).chars().take(64).collect();
            let os: String = obj.get("os").and_then(Json::as_str).unwrap_or("").chars().take(32).collect();
            let arch: String = obj.get("arch").and_then(Json::as_str).unwrap_or("").chars().take(32).collect();
            let version: String = obj.get("version").and_then(Json::as_str).unwrap_or("").chars().take(32).collect();
            let running_sessions = obj.get("runningSessions").and_then(Json::integer).unwrap_or(0);
            let output_rate = if rate.is_finite() { rate.max(0.0) } else { 0.0 };
            let active_tools: Vec<String> = obj
                .get("activeTools")
                .and_then(Json::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Json::as_str)
                        .filter(|s| is_safe_tool_key(s))
                        .map(String::from)
                        .take(16)
                        .collect()
                })
                .unwrap_or_default();
            let mut tool_rates = BTreeMap::new();
            if let Some(tr) = obj.get("toolRates").and_then(Json::as_object) {
                for (k, v) in tr.iter().filter(|(k, _)| is_safe_tool_key(k)).take(16) {
                    if let Some(r) = v.number()
                        && r.is_finite()
                        && r > 0.0
                    {
                        tool_rates.insert(k.clone(), r);
                    }
                }
            }
            let today_obj = obj.get("today").and_then(Json::as_object);
            let today = today_obj.and_then(TodaySummary::from_json);
            let mut today_outputs = BTreeMap::new();
            if let Some(map) = today_obj.and_then(|t| t.get("outputs")).and_then(Json::as_object) {
                for (k, v) in map.iter().filter(|(k, _)| is_safe_tool_key(k)).take(32) {
                    if let Some(n) = v.integer() {
                        today_outputs.insert(k.clone(), n.max(0));
                    }
                }
            }
            let today_sample_at = today_obj
                .and_then(|t| {
                    t.get("end")
                        .or_else(|| t.get("updatedAt"))
                        .or_else(|| t.get("measuredAt"))
                        .or_else(|| t.get("sampleAt"))
                        .and_then(Json::number)
                        .filter(|v| v.is_finite() && *v > 0.0)
                })
                .or_else(|| obj.get("updatedAt").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0));
            let today_cached = today_obj.is_some_and(|t| t.get("cached").is_some_and(Json::is_truthy));
            let sent_at = obj.get("sentAt").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0);
            let usage_rev = obj
                .get("usageRev")
                .and_then(Json::as_str)
                .map(|s| s.trim().chars().take(80).collect::<String>())
                .filter(|s| !s.is_empty());
            let live_flag = obj.get("live").and_then(Json::as_bool);
            let wants_wait = obj.get("wait").and_then(Json::as_bool).unwrap_or(false);
            let live_reason = obj
                .get("liveReason")
                .and_then(Json::as_str)
                .map(|s| s.trim().chars().take(32).collect::<String>())
                .filter(|s| !s.is_empty());
            let state_str = obj
                .get("state")
                .and_then(Json::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| s == "working" || s == "idle");

            let ts = now();
            let pkt = HeartbeatPacket {
                device_id: device_id.clone(),
                name: name.clone(),
                os: os.clone(),
                arch: arch.clone(),
                version: version.clone(),
                state: state_str,
                running_sessions,
                active_tools: active_tools.clone(),
                output_rate,
                tool_rates,
                today,
                today_outputs,
                today_sample_at,
                today_cached,
                sent_at,
                usage_rev,
                live: live_flag,
                live_reason,
            };
            // A SwiftBar heartbeat never waits, and yields to the app reporting the same device: it ends no hold.
            let swiftbar = pkt.live_reason.as_deref() == Some("swiftbar");
            let (reply, persist, beat) = {
                let mut guard = state.live.lock().expect("the live lock");
                let beat = (!swiftbar).then(|| guard.newest_beat(&device_id));
                let r = guard.on_heartbeat(pkt, ts);
                let p = if r.persist_db { Some(guard.heartbeat_persist(&device_id)) } else { None };
                (r, p, beat)
            };
            if beat.is_some_and(|(_, released)| released) {
                state.live_wake.notify_all();
            }
            let held_id = device_id.clone();
            if reply.persist_db {
                let input = HeartbeatInput {
                    device_id,
                    name,
                    os,
                    arch,
                    version,
                    running_sessions,
                    output_rate,
                    active_tools,
                    persist,
                };
                if let Err(err) = state.store.upsert_heartbeat(&input, ts) {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }));
                    return;
                }
            }
            let reply = match beat {
                Some((token, _)) if wants_wait && reply.mode == "normal" && !reply.send_usage => {
                    hold_for_live(state, &held_id, token, reply)
                }
                _ => reply,
            };
            write_json(
                &mut stream,
                200,
                "OK",
                &Json::Object(object! {
                    "ok" => true,
                    "next" => reply.next as i64,
                    "mode" => reply.mode,
                    "sendUsage" => reply.send_usage,
                    // Says a desktop may open this board with its key in the address (`#admin=`), which it reads
                    // and takes off at once: an older Hub would leave the key showing.
                    "hubVersion" => starmeter_core::VERSION,
                }),
            );
        }
        ("POST", "/api/v1/usage") => {
            if !has_agent_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let body = match read_request_body(&mut stream, &head, deadline) {
                Ok(b) => b,
                Err(413) => {
                    write_json(
                        &mut stream,
                        413,
                        "Payload Too Large",
                        &Json::Object(object! { "error" => "payload too large" }),
                    );
                    return;
                }
                Err(_) => {
                    write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid body" }));
                    return;
                }
            };
            let Ok(parsed) = Json::parse(&body) else {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid json" }));
                return;
            };
            if has_non_finite(&parsed) {
                write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &Json::Object(object! { "error" => "non-finite number rejected" }),
                );
                return;
            }
            let Some(obj) = parsed.as_object() else {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid json" }));
                return;
            };
            let payload = obj.get("payload").and_then(Json::as_object).cloned().unwrap_or_else(|| obj.clone());
            let device_id = payload
                .get("device")
                .or_else(|| obj.get("device"))
                .and_then(Json::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if !is_safe_device_id(&device_id) || payload.get("ranges").and_then(Json::as_object).is_none() {
                write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &Json::Object(object! { "error" => "invalid usage payload" }),
                );
                return;
            }
            let name: String = payload
                .get("name")
                .or_else(|| obj.get("name"))
                .and_then(Json::as_str)
                .unwrap_or(&device_id)
                .chars()
                .take(64)
                .collect();
            let usage_rev = obj
                .get("usageRev")
                .and_then(Json::as_str)
                .map(|s| s.trim().chars().take(80).collect::<String>())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let raw = Json::Object(payload.clone()).serialized();
                    Some(stable_payload_digest(raw.as_bytes()))
                });
            let os: String = obj.get("os").and_then(Json::as_str).unwrap_or("").chars().take(32).collect();
            let arch: String = obj.get("arch").and_then(Json::as_str).unwrap_or("").chars().take(32).collect();
            let version: String = payload
                .get("version")
                .or_else(|| obj.get("version"))
                .and_then(Json::as_str)
                .unwrap_or("")
                .chars()
                .take(32)
                .collect();
            let today_window = store::extract_usage_today_window(&payload);
            let input = UsageInput {
                device_id: device_id.clone(),
                name: name.clone(),
                os: os.clone(),
                arch: arch.clone(),
                version: version.clone(),
                usage_payload: payload,
                balances: obj.get("balances").and_then(Json::as_array).cloned(),
                subscriptions: obj.get("subscriptions").and_then(Json::as_array).cloned(),
            };
            let ts = now();
            match state.store.upsert_usage(&input, ts) {
                Ok(()) => {
                    state.live.lock().expect("the live lock").on_usage(
                        &device_id,
                        &name,
                        &os,
                        &arch,
                        &version,
                        usage_rev,
                        today_window,
                        ts,
                    );
                    write_json(&mut stream, 200, "OK", &Json::Object(object! { "ok" => true }));
                }
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", "/api/v1/devices") => {
            // Raw device payloads synced back to desktop Starmeter always require the agent key.
            if !has_agent_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let exclude = query_param(&head.query, "exclude");
            // Who is online tells which quiet rows a reinstall replaced; those are left out (R15-06).
            let ts = now();
            let overlay = state.live.lock().expect("the live lock").online_overlay(ts);
            // The other computers' payloads only when one of them uploaded since the caller last read them (UX-6). The
            // tag alone is read without the uploads; the payloads are sent with the tag read with them (R17-11).
            if let Some(given) = head.if_none_match.as_deref()
                && let Ok(tag) = state.store.device_payloads_tag(exclude, ts, Some(&overlay))
                && given == tag
            {
                write_not_modified(&mut stream, &tag);
                return;
            }
            match state.store.device_payloads_tagged(exclude, ts, Some(&overlay)) {
                Ok((tag, devices)) => {
                    let body = Json::Object(object! { "devices" => Json::Array(devices) });
                    write_json_etag(&mut stream, &tag, &body);
                }
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("DELETE", path) if path.starts_with("/api/v1/devices/") => {
            if !has_agent_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let id = path.trim_start_matches("/api/v1/devices/").trim();
            if !is_safe_device_id(id) {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid id" }));
                return;
            }
            match state.store.delete_device(id) {
                Ok(deleted) => {
                    state.live.lock().expect("the live lock").on_delete(id);
                    // A heartbeat of this device still held is answered now: leaving the Hub doesn't wait it out.
                    state.live_wake.notify_all();
                    write_json(&mut stream, 200, "OK", &Json::Object(object! { "deleted" => deleted }));
                }
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", "/api/v1/overview") => {
            if !has_view_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let range = query_param(&head.query, "range").unwrap_or("today");
            let device = query_param(&head.query, "device");
            let ts = now();
            let overlay = state.live.lock().expect("the live lock").online_overlay(ts);
            match state.store.overview(range, device, ts, Some(&overlay)) {
                Ok(ov) => write_json(&mut stream, 200, "OK", &Json::Object(ov)),
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", "/api/v1/snapshot") => {
            if !has_view_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let range = query_param(&head.query, "range").unwrap_or("today");
            let group = query_param(&head.query, "group").unwrap_or("tool");
            let device = query_param(&head.query, "device");
            let can_delete = has_agent_auth(state, &head);
            let ts = now();
            let (usage_ver, overlay, stats_tag) = {
                let live = state.live.lock().expect("the live lock");
                (live.usage_version(), live.online_overlay(ts), live.statistics_tag(ts))
            };
            let dev_tag = device.unwrap_or("all");
            let online = store::online_tag(&overlay);
            let etag = format!(
                "\"{}-v{usage_ver}-{range}-{group}-{dev_tag}-h{stats_tag}-o{online}-{}\"",
                boot_id(),
                if can_delete { 1 } else { 0 }
            );
            if etag_matches(head.if_none_match.as_deref(), &etag) {
                write_not_modified(&mut stream, &etag);
                return;
            }
            match state.store.snapshot(range, group, device, ts, Some(&overlay), assets::logo_svg) {
                Ok(mut snap) => {
                    if let Some(dash) = snap.get_mut("dashboard").and_then(Json::as_object_mut) {
                        dash.insert("hubCanDelete", can_delete);
                        dash.insert("hubAuthProtected", state.view_token.is_some());
                        dash.insert("usageVersion", usage_ver as i64);
                        dash.insert("statsTag", stats_tag);
                        dash.insert("hubBoot", boot_id());
                    }
                    write_json_etag(&mut stream, &etag, &Json::Object(snap));
                }
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", "/api/v1/status") => {
            if !has_view_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let watch = query_param(&head.query, "watch") == Some("1");
            let fresh = query_param(&head.query, "fresh") == Some("1");
            let since = query_param(&head.query, "since").and_then(|s| s.parse::<u64>().ok());
            let client_epoch = query_param(&head.query, "epoch");
            let device = query_param(&head.query, "device");
            let can_delete = has_agent_auth(state, &head);
            let mut guard = state.live.lock().expect("the live lock");
            let effective_since =
                if client_epoch.is_some_and(|e| !e.is_empty() && e != guard.epoch()) { None } else { since };
            let mut status =
                guard.status(watch, fresh, effective_since, device, can_delete, state.view_token.is_some(), now());
            drop(guard);
            status.insert("hubBoot", boot_id());
            if watch {
                state.live_wake.notify_all();
            }
            write_json(&mut stream, 200, "OK", &Json::Object(status));
        }
        ("GET", "/api/v1/widget") => {
            if !has_view_auth(state, &head) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            match state.store.widget_snapshot(now()) {
                Ok(snap) => write_json(&mut stream, 200, "OK", &Json::Object(snap)),
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", path) => {
            if let Some((mime, bytes)) = assets::ui_asset(path) {
                let cache = if path.starts_with("/assets/") || path.starts_with("/fonts/") {
                    "public, max-age=31536000, immutable"
                } else if path.starts_with("/favicon") || path.starts_with("/icon-") || path == "/apple-touch-icon.png"
                {
                    "public, max-age=86400"
                } else {
                    "no-cache"
                };
                write_response_with_cache(&mut stream, 200, "OK", mime, cache, bytes);
            } else {
                write_json(&mut stream, 404, "Not Found", &Json::Object(object! { "error" => "not found" }));
            }
        }
        _ => write_json(&mut stream, 404, "Not Found", &Json::Object(object! { "error" => "not found" })),
    }
}

struct ConnGuard(Arc<AtomicUsize>);
impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn main() {
    let cfg = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(err) => {
            eprintln!("starmeter-hub: {err}");
            std::process::exit(2);
        }
    };
    let store = match HubStore::open(&cfg.data_dir) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("starmeter-hub: failed to open data dir {}: {err}", cfg.data_dir.display());
            std::process::exit(1);
        }
    };
    let listener = match TcpListener::bind(&cfg.listen) {
        Ok(l) => l,
        Err(err) => {
            eprintln!("starmeter-hub: failed to bind {}: {err}", cfg.listen);
            std::process::exit(1);
        }
    };
    eprintln!(
        "starmeter-hub {} listening on http://{} (data: {})",
        starmeter_core::VERSION,
        cfg.listen,
        cfg.data_dir.display()
    );
    let display_url =
        if let Some(port) = cfg.listen.strip_prefix("0.0.0.0:").or_else(|| cfg.listen.strip_prefix("[::]:")) {
            format!("http://127.0.0.1:{port}（远程请用反代域名或 http://<服务器IP>:{port}）")
        } else {
            format!("http://{}", cfg.listen)
        };
    let agent_path = cfg.data_dir.join("agent-token");
    if cfg.agent_source == TokenSource::Generated {
        eprintln!("================================================================");
        eprintln!("  Starmeter Hub 首次启动，已自动生成并保存上报 Key（重启不变）:");
        eprintln!("  上报 Key (各设备连接 Hub 用): {}", cfg.agent_token);
        eprintln!("    文件: {}", agent_path.display());
        // With a view password set the board asks for it; the log said it opened without one (UX-27).
        if cfg.view_source.is_some() {
            eprintln!("  打开看板: {display_url}（已设访问密码，打开后输入 STARMETER_HUB_VIEW_TOKEN）");
        } else {
            eprintln!("  打开看板: {display_url}（浏览器直接打开，无需 Key）");
        }
        eprintln!("  Linux 上报: starmeter agent init --hub <你的Hub地址> --token {}", cfg.agent_token);
        if cfg.view_source.is_none() {
            eprintln!("  如需给网页看板加访问密码，可设置 STARMETER_HUB_VIEW_TOKEN");
        }
        eprintln!("================================================================");
    } else {
        match cfg.agent_source {
            TokenSource::EnvOrFlag => {
                eprintln!("starmeter-hub: agent key loaded from env/flag (STARMETER_HUB_AGENT_TOKEN / --agent-token)");
            }
            TokenSource::SavedFile => {
                eprintln!("starmeter-hub: agent key loaded from {}", agent_path.display());
            }
            TokenSource::Generated => {}
        }
        if cfg.view_source.is_some() {
            eprintln!("starmeter-hub: web view password enabled (STARMETER_HUB_VIEW_TOKEN / --view-token)");
        } else {
            eprintln!(
                "starmeter-hub: web dashboard open at {display_url} (set STARMETER_HUB_VIEW_TOKEN to require a password)"
            );
        }
    }
    let seeds = store.seed_devices().unwrap_or_default();
    let live = Mutex::new(LiveState::new(cfg.heartbeat_secs, cfg.live_interval_secs, seeds));
    let state = Arc::new(ServerState {
        store,
        live,
        live_wake: std::sync::Condvar::new(),
        agent_token: cfg.agent_token,
        view_token: cfg.view_token,
    });
    let active = Arc::new(AtomicUsize::new(0));
    for mut incoming in listener.incoming().flatten() {
        if active.load(Ordering::Relaxed) >= MAX_CONCURRENT_CONNS {
            write_json(
                &mut incoming,
                503,
                "Service Unavailable",
                &Json::Object(object! { "error" => "too many connections" }),
            );
            continue;
        }
        active.fetch_add(1, Ordering::Relaxed);
        let guard = ConnGuard(active.clone());
        let state = state.clone();
        if std::thread::Builder::new()
            .name("hub-conn".into())
            .spawn(move || {
                let _guard = guard;
                handle(&state, incoming);
            })
            .is_err()
        {
            // guard dropped automatically on spawn error
            continue;
        }
    }
}

/// Tool keys in heartbeat payloads must look like short module IDs (`[a-z0-9-]`, <= 32 chars; `R13-5`).
fn is_safe_tool_key(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use starmeter_core::http::{self, Request};

    #[test]
    fn hub_server_end_to_end_auth_heartbeats_aggregation_and_widget() {
        let data_dir = std::env::temp_dir().join(format!("starmeter-hub-test-{}", runtime::random_hex(8)));
        let store = HubStore::open(&data_dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(ServerState {
            store,
            live: Mutex::new(LiveState::new(10, 2, Vec::new())),
            live_wake: std::sync::Condvar::new(),
            agent_token: "secret-agent-tok".into(),
            view_token: Some("secret-view-tok".into()),
        });
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let state_bg = state.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        handle(&state_bg, stream);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });

        let base = format!("http://127.0.0.1:{port}");
        let post = |path: &str, token: &str, body: Json| {
            http::send(
                &format!("{base}{path}"),
                Request {
                    method: "POST",
                    headers: vec![
                        ("Authorization", format!("Bearer {token}")),
                        ("Content-Type", "application/json".into()),
                    ],
                    body: Some(body.serialized().into_bytes()),
                    timeout: 5.0,
                    direct: true,
                    ..Request::default()
                },
            )
            .unwrap()
        };
        let get = |path: &str, token: Option<&str>| {
            let mut headers = Vec::new();
            if let Some(t) = token {
                headers.push(("Authorization", format!("Bearer {t}")));
            }
            http::send(
                &format!("{base}{path}"),
                Request { method: "GET", headers, timeout: 5.0, direct: true, ..Request::default() },
            )
            .unwrap()
        };

        // 1. Auth checks: password-protected view endpoints reject anonymous, write & /devices strictly require agent key.
        assert_eq!(get("/api/v1/overview", None).status, 401);
        assert_eq!(get("/api/v1/devices", None).status, 401);
        assert_eq!(get("/api/v1/devices", Some("secret-view-tok")).status, 401);
        let devices = get("/api/v1/devices", Some("secret-agent-tok"));
        assert_eq!(devices.status, 200);
        // UX-6: the same payloads read again come back empty.
        let devices_tag = devices.header("ETag").expect("the devices carry a tag").to_string();
        let again = |tag: &str| {
            http::send(
                &format!("{base}/api/v1/devices"),
                Request {
                    method: "GET",
                    headers: vec![("Authorization", "Bearer secret-agent-tok".into()), ("If-None-Match", tag.into())],
                    timeout: 5.0,
                    direct: true,
                    ..Request::default()
                },
            )
            .unwrap()
        };
        assert_eq!(again(&devices_tag).status, 304);
        assert_eq!(again("\"d-other\"").status, 200);
        assert_eq!(post("/api/v1/auth/check", "wrong", Json::Object(object! {})).status, 401);
        assert_eq!(post("/api/v1/auth/check", "secret-view-tok", Json::Object(object! {})).status, 401);
        assert_eq!(post("/api/v1/auth/check", "secret-agent-tok", Json::Object(object! {})).status, 200);

        // 2. HUB-1: oversized header gets 431 cleanly without OOM.
        {
            let mut raw = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
            let huge = format!("GET /healthz HTTP/1.1\r\nX-Big: {}\r\n\r\n", "A".repeat(20_000));
            let _ = raw.write_all(huge.as_bytes());
            let mut resp_buf = String::new();
            let _ = raw.read_to_string(&mut resp_buf);
            assert!(resp_buf.starts_with("HTTP/1.1 431"), "expected 431, got: {resp_buf}");
        }

        // 3. HUB-9(1): non-finite NaN / Infinity rejected with 400.
        {
            let mut raw = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
            let bad = r#"{"device":"gpu1","outputRate":Infinity}"#;
            let req = format!(
                "POST /api/v1/heartbeat HTTP/1.1\r\nAuthorization: Bearer secret-agent-tok\r\nContent-Length: {}\r\n\r\n{bad}",
                bad.len()
            );
            raw.write_all(req.as_bytes()).unwrap();
            let mut resp_buf = String::new();
            let _ = raw.read_to_string(&mut resp_buf);
            assert!(resp_buf.starts_with("HTTP/1.1 400"), "expected 400 for Infinity, got: {resp_buf}");
        }

        // 4. Push heartbeats & multi-machine usage (including stale yesterday record for HUB-6).
        let ts = now();
        let today_start = ts - 600.0;
        let today_end = ts;
        let today_day = runtime::today();
        let yesterday_day = "2000-01-01";

        let hb_ok = post(
            "/api/v1/heartbeat",
            "secret-agent-tok",
            object! {
                "device" => "linux-gpu-1", "name" => "Ubuntu GPU", "os" => "linux", "arch" => "x86_64",
                "runningSessions" => 2, "outputRate" => 84.5, "activeTools" => vec!["claude"],
            }
            .into(),
        );
        assert_eq!(hb_ok.status, 200);
        assert_eq!(
            Json::parse(&hb_ok.body).unwrap().get("hubVersion").and_then(Json::as_str),
            Some(starmeter_core::VERSION)
        );

        let usage_linux = post(
            "/api/v1/usage",
            "secret-agent-tok",
            object! {
                "os" => "linux", "arch" => "x86_64",
                "payload" => object! {
                    "schema" => 1, "device" => "linux-gpu-1", "name" => "Ubuntu GPU", "updatedAt" => ts,
                    "ranges" => object! {
                        "today" => object! {
                            "start" => today_start, "end" => today_end, "day" => today_day.as_str(),
                            "sources" => object! {
                                "claude" => object! {
                                    "summary" => object! { "totalTokens" => 5000, "requests" => 10, "estimatedCostUsd" => 0.42 },
                                    "models" => vec![object! { "model" => "claude-sonnet-4-6", "totalTokens" => 5000, "requests" => 10, "estimatedCostUsd" => 0.42 }],
                                }
                            }
                        }
                    }
                }
            }
            .into(),
        );
        assert_eq!(usage_linux.status, 200);

        let usage_mac = post(
            "/api/v1/usage",
            "secret-agent-tok",
            object! {
                "os" => "macos", "arch" => "aarch64",
                "balances" => vec![object! { "id" => "deepseek", "label" => "DeepSeek", "value" => "余额 ¥42.00", "level" => "normal" }],
                "payload" => object! {
                    "schema" => 1, "device" => "macbook-pro", "name" => "MacBook Pro", "updatedAt" => ts,
                    "ranges" => object! {
                        "today" => object! {
                            "start" => today_start, "end" => today_end, "day" => today_day.as_str(),
                            "sources" => object! {
                                "codex" => object! {
                                    "summary" => object! { "totalTokens" => 3000, "requests" => 5, "estimatedCostUsd" => 0.18 },
                                }
                            }
                        }
                    }
                }
            }
            .into(),
        );
        assert_eq!(usage_mac.status, 200);

        // Stale yesterday device (HUB-6): uploaded recently, but day is yesterday -> must NOT count in today!
        let usage_stale = post(
            "/api/v1/usage",
            "secret-agent-tok",
            object! {
                "os" => "linux", "arch" => "x86_64",
                "payload" => object! {
                    "schema" => 1, "device" => "stale-box", "name" => "Stale Box", "updatedAt" => ts - 30.0 * 3600.0,
                    "ranges" => object! {
                        "today" => object! {
                            "start" => today_start - 86_400.0, "end" => today_start - 1.0, "day" => yesterday_day,
                            "sources" => object! {
                                "claude" => object! {
                                    "summary" => object! { "totalTokens" => 99999, "requests" => 99, "estimatedCostUsd" => 99.0 },
                                }
                            }
                        }
                    }
                }
            }
            .into(),
        );
        assert_eq!(usage_stale.status, 200);

        // 5. Combined overview excludes stale yesterday device & merges linux + mac (5000 + 3000 = 8000).
        let ov_resp = get("/api/v1/overview?range=today", Some("secret-view-tok"));
        assert_eq!(ov_resp.status, 200);
        let ov = Json::parse(&ov_resp.body).unwrap();
        assert_eq!(ov.get("summary").and_then(|s| s.get("tokens")).and_then(Json::integer), Some(8000));
        assert_eq!(ov.get("summary").and_then(|s| s.get("runningSessions")).and_then(Json::integer), Some(2));
        assert_eq!(ov.get("apiBalances").and_then(Json::as_array).unwrap().len(), 1);

        // 6. Per-device filter scopes summary, sessions, AND balances (HUB-9(5)).
        let single_resp = get("/api/v1/overview?range=today&device=linux-gpu-1", Some("secret-view-tok"));
        let single = Json::parse(&single_resp.body).unwrap();
        assert_eq!(single.get("summary").and_then(|s| s.get("tokens")).and_then(Json::integer), Some(5000));
        assert_eq!(single.get("summary").and_then(|s| s.get("totalDevices")).and_then(Json::integer), Some(1));
        assert_eq!(single.get("summary").and_then(|s| s.get("runningSessions")).and_then(Json::integer), Some(2));
        assert_eq!(single.get("apiBalances").and_then(Json::as_array).unwrap().len(), 0);

        // 7. Widget endpoint works with view token.
        let wid_resp = get("/api/v1/widget", Some("secret-view-tok"));
        assert_eq!(wid_resp.status, 200);
        let wid = Json::parse(&wid_resp.body).unwrap();
        assert_eq!(wid.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(8000));

        // 8. Unified Web UI snapshot & status endpoints enforce auth; old /api/v1/live is removed (404).
        assert_eq!(get("/api/v1/snapshot", None).status, 401);
        assert_eq!(get("/api/v1/status", None).status, 401);
        assert_eq!(get("/api/v1/live", Some("secret-view-tok")).status, 404);
        let snap_resp = get("/api/v1/snapshot?range=today&group=tool", Some("secret-view-tok"));
        assert_eq!(snap_resp.status, 200);
        // ETag & 304 Not Modified support (`DESIGN.md` §5.4).
        let etag = snap_resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("etag"))
            .map(|(_, v)| v.clone())
            .expect("snapshot response must carry ETag");
        let not_mod = http::send(
            &format!("{base}/api/v1/snapshot?range=today&group=tool"),
            Request {
                method: "GET",
                headers: vec![("Authorization", "Bearer secret-view-tok".into()), ("If-None-Match", etag.clone())],
                timeout: 5.0,
                direct: true,
                ..Request::default()
            },
        )
        .unwrap();
        assert_eq!(not_mod.status, 304);
        let snap = Json::parse(&snap_resp.body).unwrap();
        let providers = snap.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap();
        assert_eq!(providers.len(), 2);
        assert_eq!(snap.get("entries").and_then(Json::as_array).unwrap().len(), 1);
        let snap_model =
            Json::parse(&get("/api/v1/snapshot?range=today&group=model", Some("secret-view-tok")).body).unwrap();
        assert_eq!(snap_model.get("dashboard").and_then(|d| d.get("grouping")).and_then(Json::as_str), Some("model"));
        let snap_dev =
            Json::parse(&get("/api/v1/snapshot?range=today&device=linux-gpu-1", Some("secret-view-tok")).body).unwrap();
        assert_eq!(
            snap_dev.get("dashboard").and_then(|d| d.get("deviceScope")).and_then(Json::as_str),
            Some("linux-gpu-1")
        );
        assert_eq!(
            snap_dev.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap().len(),
            1
        );
        // HUB-21: view token sees hubCanDelete=false & hubAuthProtected=true; agent token sees hubCanDelete=true.
        assert_eq!(snap.get("dashboard").and_then(|d| d.get("hubCanDelete")).and_then(Json::as_bool), Some(false));
        assert_eq!(snap.get("dashboard").and_then(|d| d.get("hubAuthProtected")).and_then(Json::as_bool), Some(true));
        let snap_admin =
            Json::parse(&get("/api/v1/snapshot?range=today&group=tool", Some("secret-agent-tok")).body).unwrap();
        assert_eq!(snap_admin.get("dashboard").and_then(|d| d.get("hubCanDelete")).and_then(Json::as_bool), Some(true));
        // HUB-19: device list stays deterministically sorted by name regardless of heartbeat recency.
        let names: Vec<String> = snap
            .get("dashboard")
            .and_then(|d| d.get("deviceList"))
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|d| d.get("name").and_then(Json::as_str).map(String::from))
            .collect();
        let mut sorted = names.clone();
        sorted.sort_by_key(|s| s.to_ascii_lowercase());
        assert_eq!(names, sorted);
        // A device's row names the tools it used most in the range, most first, each with its tokens.
        let device_tools: Vec<Vec<(String, f64)>> = snap
            .get("dashboard")
            .and_then(|d| d.get("deviceList"))
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|d| {
                d.get("tools")
                    .and_then(Json::as_array)
                    .expect("every device row has its tools")
                    .iter()
                    .map(|t| {
                        (
                            t.get("id").and_then(Json::as_str).unwrap_or_default().to_string(),
                            t.get("tokens").and_then(Json::number).unwrap_or(0.0),
                        )
                    })
                    .collect()
            })
            .collect();
        assert!(device_tools.iter().any(|tools| !tools.is_empty()));
        for tools in &device_tools {
            assert!(tools.len() <= 4);
            assert!(tools.iter().all(|(id, tokens)| !id.is_empty() && *tokens > 0.0));
            assert!(tools.windows(2).all(|w| w[0].1 >= w[1].1));
        }

        // HUB-13: a device whose local clock is 1 hour fast (`updatedAt = now + 3600`) must still be counted!
        let fast_clock_resp = post(
            "/api/v1/usage",
            "secret-agent-tok",
            object! {
                "os" => "linux",
                "payload" => object! {
                    "schema" => 1,
                    "device" => "fast-clock-node",
                    "name" => "Fast Clock Node",
                    "updatedAt" => ts + 3600.0,
                    "ranges" => object! {
                        "today" => object! {
                            "start" => today_start,
                            "end" => ts + 3600.0,
                            "day" => today_day.as_str(),
                            "sources" => object! {
                                "claude" => object! {
                                    "summary" => object! { "totalTokens" => 700, "requests" => 1, "estimatedCostUsd" => 0.7 },
                                }
                            }
                        }
                    }
                }
            }
            .into(),
        );
        assert_eq!(fast_clock_resp.status, 200);
        let ov_after_fast = Json::parse(&get("/api/v1/overview?range=today", Some("secret-view-tok")).body).unwrap();
        assert_eq!(ov_after_fast.get("summary").and_then(|s| s.get("tokens")).and_then(Json::integer), Some(8700));

        // HUB-14: auto-generated agent-token file persists across restarts.
        let (tok_a1, src_a1) = load_or_create_token_file(&data_dir, "agent-token").unwrap();
        assert_eq!(src_a1, TokenSource::Generated);
        let (tok_a2, src_a2) = load_or_create_token_file(&data_dir, "agent-token").unwrap();
        assert_eq!(src_a2, TokenSource::SavedFile);
        assert_eq!(tok_a1, tok_a2);

        // /api/v1/status works with watch=0 and watch=1 (returning samples & events only when watch=1).
        let st0_resp = get("/api/v1/status?watch=0", Some("secret-view-tok"));
        assert_eq!(st0_resp.status, 200);
        let st0 = Json::parse(&st0_resp.body).unwrap();
        assert!(st0.get("samples").is_none());
        assert_eq!(st0.get("hubBoot").and_then(Json::as_str), Some(boot_id()));
        assert_eq!(snap.get("dashboard").unwrap().get("hubBoot"), st0.get("hubBoot"));
        assert!(st0.get("statsTag").and_then(Json::as_str).is_some());
        assert_eq!(snap.get("dashboard").unwrap().get("statsTag"), st0.get("statsTag"));
        let st1_resp = get("/api/v1/status?watch=1&since=0", Some("secret-view-tok"));
        assert_eq!(st1_resp.status, 200);
        let st1 = Json::parse(&st1_resp.body).unwrap();
        assert!(st1.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).is_some());
        assert!(st1.get("events").and_then(Json::as_array).is_some());

        // A computer uploaded since: the devices' tag from before reads them again (UX-6).
        let after = again(&devices_tag);
        assert_eq!(after.status, 200);
        assert_ne!(after.header("ETag"), Some(devices_tag.as_str()));

        // Uploading usage bumps usageVersion so the old ETag returns 200 again.
        let snap_after = http::send(
            &format!("{base}/api/v1/snapshot?range=today&group=tool"),
            Request {
                method: "GET",
                headers: vec![("Authorization", "Bearer secret-view-tok".into()), ("If-None-Match", etag)],
                timeout: 5.0,
                direct: true,
                ..Request::default()
            },
        )
        .unwrap();
        assert_eq!(snap_after.status, 200);

        let index_resp = get("/", None);
        assert_eq!(index_resp.status, 200);
        assert!(String::from_utf8_lossy(&index_resp.body).contains("Starmeter"));

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn hub_default_open_dashboard_allows_anonymous_view_while_protecting_agent_endpoints() {
        let data_dir = std::env::temp_dir().join(format!("starmeter-hub-open-test-{}", runtime::random_hex(8)));
        let store = HubStore::open(&data_dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(ServerState {
            store,
            live: Mutex::new(LiveState::new(10, 2, Vec::new())),
            live_wake: std::sync::Condvar::new(),
            agent_token: "secret-agent-only".into(),
            view_token: None,
        });
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let state_bg = state.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        handle(&state_bg, stream);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });

        let base = format!("http://127.0.0.1:{port}");
        let get = |path: &str, token: Option<&str>| {
            let mut headers = Vec::new();
            if let Some(t) = token {
                headers.push(("Authorization", format!("Bearer {t}")));
            }
            http::send(
                &format!("{base}{path}"),
                Request { method: "GET", headers, timeout: 5.0, direct: true, ..Request::default() },
            )
            .unwrap()
        };

        // Public dashboard endpoints work without any API key (Komari style).
        let snap_resp = get("/api/v1/snapshot?range=today&group=tool", None);
        assert_eq!(snap_resp.status, 200);
        let snap = Json::parse(&snap_resp.body).unwrap();
        assert_eq!(snap.get("dashboard").and_then(|d| d.get("hubAuthProtected")).and_then(Json::as_bool), Some(false));
        assert_eq!(snap.get("dashboard").and_then(|d| d.get("hubCanDelete")).and_then(Json::as_bool), Some(false));
        assert_eq!(get("/api/v1/overview?range=today", None).status, 200);
        assert_eq!(get("/api/v1/status?watch=0", None).status, 200);
        assert_eq!(get("/api/v1/live", None).status, 404);
        assert_eq!(get("/api/v1/widget", None).status, 200);

        // Agent / device management endpoints still strictly require agent_token.
        assert_eq!(get("/api/v1/devices", None).status, 401);
        assert_eq!(get("/api/v1/devices", Some("secret-agent-only")).status, 200);
        let auth_anon = http::send(
            &format!("{base}/api/v1/auth/check"),
            Request { method: "POST", body: Some(b"{}".to_vec()), timeout: 5.0, direct: true, ..Request::default() },
        )
        .unwrap();
        assert_eq!(auth_anon.status, 401);

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn a_waiting_heartbeat_goes_live_the_moment_someone_watches_and_keeps_its_pace_otherwise() {
        let data_dir = std::env::temp_dir().join(format!("starmeter-hub-hold-test-{}", runtime::random_hex(8)));
        let store = HubStore::open(&data_dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // A 4 s heartbeat: a waiting one is held up to 3 s.
        let state = Arc::new(ServerState {
            store,
            live: Mutex::new(LiveState::new(4, 2, Vec::new())),
            live_wake: std::sync::Condvar::new(),
            agent_token: "agent".into(),
            view_token: None,
        });
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let state_bg = state.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let st = state_bg.clone();
                        std::thread::spawn(move || handle(&st, stream));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        let base = format!("http://127.0.0.1:{port}");
        let beat = move |device: &str, live: bool, wait: bool| {
            let body = object! {
                "device" => device, "name" => device, "version" => "6.0.50", "os" => "macos", "arch" => "aarch64",
                "state" => "idle", "runningSessions" => 0, "activeTools" => Json::Array(Vec::new()),
                "outputRate" => 0.0, "sentAt" => now(), "live" => live, "wait" => wait,
            };
            let started = Instant::now();
            let resp = http::send(
                &format!("{base}/api/v1/heartbeat"),
                Request {
                    method: "POST",
                    headers: vec![("Authorization", "Bearer agent".into())],
                    body: Some(Json::Object(body).serialized().into_bytes()),
                    timeout: 30.0,
                    direct: true,
                    ..Request::default()
                },
            )
            .unwrap();
            assert_eq!(resp.status, 200);
            (Json::parse(&resp.body).unwrap(), started.elapsed())
        };
        let base_watch = format!("http://127.0.0.1:{port}");
        let watch = move |device: &str| {
            let resp = http::send(
                &format!("{base_watch}/api/v1/status?watch=1&device={device}"),
                Request { method: "GET", timeout: 5.0, direct: true, ..Request::default() },
            )
            .unwrap();
            assert_eq!(resp.status, 200);
        };

        // Nobody watching: held nearly its interval, answered with that interval, so the pace stays the same.
        let (reply, took) = beat("dev-w", true, true);
        assert_eq!(reply.get("mode").and_then(Json::as_str), Some("normal"));
        assert_eq!(reply.get("next").and_then(Json::integer), Some(4));
        assert!(took >= Duration::from_millis(2500) && took < Duration::from_secs(6), "held {took:?}");

        // Someone opens its page while the heartbeat is held: it goes live at once, not at the next heartbeat.
        let beat_bg = beat.clone();
        let held = std::thread::spawn(move || beat_bg("dev-w", true, true));
        std::thread::sleep(Duration::from_millis(400));
        watch("dev-w");
        let (reply, took) = held.join().unwrap();
        assert_eq!(reply.get("mode").and_then(Json::as_str), Some("live"));
        assert_eq!(reply.get("next").and_then(Json::integer), Some(1));
        assert!(took < Duration::from_millis(1500), "went live after {took:?}");

        // Not asking to wait, or not able to go live: answered at once as before.
        let (reply, took) = beat("dev-x", true, false);
        assert_eq!(reply.get("mode").and_then(Json::as_str), Some("normal"));
        assert!(took < Duration::from_secs(1), "answered after {took:?}");
        let (_, took) = beat("dev-y", false, true);
        let (reply, took_again) = beat("dev-y", false, true);
        assert_eq!(reply.get("mode").and_then(Json::as_str), Some("normal"));
        assert!(
            took < Duration::from_secs(1) && took_again < Duration::from_secs(1),
            "refused live held {took_again:?}"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn a_device_holds_one_heartbeat_at_most_and_its_removal_answers_the_held_one() {
        let data_dir = std::env::temp_dir().join(format!("starmeter-hub-hold-one-{}", runtime::random_hex(8)));
        let store = HubStore::open(&data_dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // A 6 s heartbeat: a waiting one is held up to 5 s.
        let state = Arc::new(ServerState {
            store,
            live: Mutex::new(LiveState::new(6, 2, Vec::new())),
            live_wake: std::sync::Condvar::new(),
            agent_token: "agent".into(),
            view_token: None,
        });
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let state_bg = state.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let st = state_bg.clone();
                        std::thread::spawn(move || handle(&st, stream));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        let base = format!("http://127.0.0.1:{port}");
        let send = move |method: &'static str, path: &str, body: Option<Json>| {
            let started = Instant::now();
            let resp = http::send(
                &format!("{base}{path}"),
                Request {
                    method,
                    headers: vec![("Authorization", "Bearer agent".into())],
                    body: body.map(|b| b.serialized().into_bytes()),
                    timeout: 30.0,
                    direct: true,
                    ..Request::default()
                },
            )
            .unwrap();
            assert_eq!(resp.status, 200, "{method} {path}");
            (Json::parse(&resp.body).unwrap(), started.elapsed())
        };
        let beat = {
            let send = send.clone();
            move |device: &str| {
                let body = object! {
                    "device" => device, "name" => device, "version" => "6.0.55", "os" => "macos", "arch" => "aarch64",
                    "state" => "idle", "runningSessions" => 0, "activeTools" => Json::Array(Vec::new()),
                    "outputRate" => 0.0, "sentAt" => now(), "live" => true, "wait" => true,
                };
                send("POST", "/api/v1/heartbeat", Some(Json::Object(body)))
            }
        };
        let mode = |reply: &Json| reply.get("mode").and_then(Json::as_str).map(str::to_string);

        // The device sends again while its heartbeat is held (a retry after a proxy gave up, a restarted reporter):
        // the older one is answered at once, and only the newer one is held, and goes live when someone watches.
        let first = std::thread::spawn({
            let beat = beat.clone();
            move || beat("dev-r")
        });
        std::thread::sleep(Duration::from_millis(400));
        let second = std::thread::spawn({
            let beat = beat.clone();
            move || beat("dev-r")
        });
        let (reply, took) = first.join().unwrap();
        assert_eq!(mode(&reply).as_deref(), Some("normal"));
        assert!(took < Duration::from_millis(2000), "the older heartbeat was held {took:?}");
        std::thread::sleep(Duration::from_millis(300));
        send("GET", "/api/v1/status?watch=1&device=dev-r", None);
        let (reply, took) = second.join().unwrap();
        assert_eq!(mode(&reply).as_deref(), Some("live"));
        assert!(took < Duration::from_millis(2000), "went live after {took:?}");

        // Removing a device answers the heartbeat it has held: leaving the Hub doesn't wait it out.
        let held = std::thread::spawn({
            let beat = beat.clone();
            move || beat("dev-d")
        });
        std::thread::sleep(Duration::from_millis(400));
        send("DELETE", "/api/v1/devices/dev-d", None);
        let (reply, took) = held.join().unwrap();
        assert_eq!(mode(&reply).as_deref(), Some("normal"));
        assert!(took < Duration::from_millis(2000), "held {took:?} after the device was removed");
        let (status, _) = send("GET", "/api/v1/status", None);
        let ids: Vec<&str> = status
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|d| d.get("id").and_then(Json::as_str))
            .collect();
        assert_eq!(ids, ["dev-r"], "the removed device stays removed");

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn live_state_pacing_watchers_send_usage_db_throttle_and_timeouts() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let mk = |id: &str, name: &str, rev: Option<&str>, live_flag: Option<bool>| HeartbeatPacket {
            device_id: id.into(),
            name: name.into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            version: "6.0.37".into(),
            state: Some("working".into()),
            running_sessions: 1,
            active_tools: vec!["claude".into()],
            output_rate: 42.0,
            tool_rates: BTreeMap::from([("claude".into(), 42.0)]),
            today: Some(TodaySummary {
                day: "2026-12-03".into(),
                start: None,
                day_end: None,
                tz: None,
                tokens: 1000,
                output_tokens: 200,
                cost_usd: Some(0.12),
                requests: 3,
            }),
            today_outputs: BTreeMap::new(),
            today_sample_at: None,
            today_cached: false,
            sent_at: None,
            usage_rev: rev.map(String::from),
            live: live_flag,
            live_reason: None,
        };

        // 1. No watcher -> normal 10s; rev mismatch triggers sendUsage once, then 30s cooldown suppresses repeats.
        let r1 = live.on_heartbeat(mk("dev-a", "Node A", Some("rev1"), Some(true)), 100.0);
        assert_eq!(r1.mode, "normal");
        assert_eq!(r1.next, 10);
        assert!(r1.send_usage);
        assert!(r1.persist_db);

        let r2 = live.on_heartbeat(mk("dev-a", "Node A", Some("rev1"), Some(true)), 110.0);
        assert!(!r2.send_usage, "within 30s cooldown");
        assert!(!r2.persist_db, "SQLite write throttled to 60s");

        // Register uploaded usage with rev1.
        live.on_usage("dev-a", "Node A", "linux", "x86_64", "6.0.37", Some("rev1".into()), None, 111.0);
        let r3 = live.on_heartbeat(mk("dev-a", "Node A", Some("rev1"), Some(true)), 150.0);
        assert!(!r3.send_usage, "rev matches stored usageRev");

        // 2. Device B refuses live (`live: false`); Legacy C omits `live` (`None`).
        let rb = live.on_heartbeat(mk("dev-b", "Node B", Some("revb"), Some(false)), 150.0);
        assert_eq!(rb.mode, "normal");
        let rc = live.on_heartbeat(mk("dev-c", "Legacy C", None, None), 150.0);
        assert_eq!(rc.mode, "normal");

        // 3. Per-device watch=1 for dev-a only accelerates dev-a, NOT dev-b or dev-c.
        let st_watch_a = live.status(true, false, None, Some("dev-a"), false, false, 155.0);
        let devs = st_watch_a.get("devices").and_then(Json::as_array).unwrap();
        let dev_a_status = devs.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("dev-a")).unwrap();
        assert_eq!(dev_a_status.get("live").and_then(Json::as_str), Some("starting"));
        let dev_b_status = devs.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("dev-b")).unwrap();
        assert_eq!(dev_b_status.get("live").and_then(Json::as_str), Some("off"));
        let dev_c_status = devs.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("dev-c")).unwrap();
        assert_eq!(dev_c_status.get("live").and_then(Json::as_str), Some("unsupported"));

        let ra_live1 = live.on_heartbeat(mk("dev-a", "Node A", Some("rev1"), Some(true)), 160.0);
        assert_eq!(ra_live1.mode, "live");
        assert_eq!(ra_live1.next, 2);
        let ra_live2 = live.on_heartbeat(mk("dev-a", "Node A", Some("rev1"), Some(true)), 162.0);
        assert_eq!(ra_live2.mode, "live");
        assert_eq!(ra_live2.next, 2);
        let st_live_on = live.status(true, false, None, Some("dev-a"), false, false, 163.0);
        let dev_a_on = st_live_on
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|d| d.get("id").and_then(Json::as_str) == Some("dev-a"))
            .unwrap();
        assert_eq!(dev_a_on.get("live").and_then(Json::as_str), Some("on"));

        // Watching dev-a must not accelerate another live-capable device dev-d, and status must mark dev-d "standby"
        // (distinct from "off" for dev-b, "unsupported" for legacy dev-c, and "hub_disabled" when Hub turns live off).
        let rd = live.on_heartbeat(mk("dev-d", "Node D", None, Some(true)), 163.0);
        assert_eq!(rd.mode, "normal");
        assert_eq!(rd.next, 10);
        let st_scoped = live.status(true, false, None, Some("dev-a"), false, false, 164.0);
        let dev_d_status = st_scoped
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|d| d.get("id").and_then(Json::as_str) == Some("dev-d"))
            .unwrap();
        assert_eq!(dev_d_status.get("live").and_then(Json::as_str), Some("standby"));
        let mut hub_off = LiveState::new(10, 0, Vec::new());
        hub_off.on_heartbeat(mk("dev-e", "Node E", None, Some(true)), 164.0);
        let st_hub_off = hub_off.status(false, false, None, None, false, false, 165.0);
        let dev_e = st_hub_off.get("devices").and_then(Json::as_array).unwrap().first().unwrap();
        assert_eq!(dev_e.get("live").and_then(Json::as_str), Some("off"));
        assert_eq!(dev_e.get("liveReason").and_then(Json::as_str), Some("hub_disabled"));

        // HUB-LIVE-DAY-1: status excludes yesterday's heartbeat `today` summary while retaining today's offline summary.
        let zone = jiff::tz::TimeZone::system();
        let now_ts = 1_800_050_000.0;
        let today_str = starmeter_core::tally::local_day(now_ts, &zone);
        let yesterday_str = starmeter_core::tally::local_day(now_ts - 86400.0, &zone);
        let mut day_live = LiveState::new(10, 2, Vec::new());
        let mut pkt_today_offline = mk("offline-today", "Offline Today", None, Some(true));
        pkt_today_offline.today = Some(TodaySummary {
            day: today_str.clone(),
            start: None,
            day_end: None,
            tz: None,
            tokens: 200,
            output_tokens: 40,
            cost_usd: Some(2.0),
            requests: 20,
        });
        day_live.on_heartbeat(pkt_today_offline, now_ts - 600.0);
        let mut pkt_yesterday = mk("offline-yesterday", "Offline Yesterday", None, Some(true));
        pkt_yesterday.today = Some(TodaySummary {
            day: yesterday_str,
            start: None,
            day_end: None,
            tz: None,
            tokens: 9000,
            output_tokens: 1000,
            cost_usd: Some(90.0),
            requests: 900,
        });
        day_live.on_heartbeat(pkt_yesterday, now_ts - 86400.0);
        // Cross-timezone device: local calendar day is tomorrow relative to Hub, with valid local-midnight start window.
        let tomorrow_str = starmeter_core::tally::local_day(now_ts + 86400.0, &zone);
        let cross_tz_start = now_ts - 3600.0;
        day_live.on_usage(
            "cross-tz",
            "Tokyo Node",
            "macos",
            "arm64",
            "6.0.39",
            None,
            Some(live::UsageTodayWindow {
                day: Some(tomorrow_str.clone()),
                start: Some(cross_tz_start),
                day_end: Some(cross_tz_start + 86400.0),
                tz: None,
                summary: None,
                sample_at: None,
            }),
            now_ts - 30.0,
        );
        let mut pkt_cross_tz = mk("cross-tz", "Tokyo Node", None, Some(true));
        pkt_cross_tz.today = Some(TodaySummary {
            day: tomorrow_str.clone(),
            start: None,
            day_end: None,
            tz: None,
            tokens: 100,
            output_tokens: 20,
            cost_usd: Some(1.0),
            requests: 10,
        });
        day_live.on_heartbeat(pkt_cross_tz, now_ts - 5.0);
        let st_day = day_live.status(false, false, None, None, false, false, now_ts);
        assert_eq!(st_day.get("today").and_then(Json::as_str), Some(today_str.as_str()));
        let day_devs = st_day.get("devices").and_then(Json::as_array).unwrap();
        let d_today = day_devs.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("offline-today")).unwrap();
        assert_eq!(d_today.get("online").and_then(Json::as_bool), Some(false));
        assert_eq!(d_today.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(200));
        let d_yest = day_devs.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("offline-yesterday")).unwrap();
        assert!(d_yest.get("today").is_none(), "yesterday heartbeat today summary must be excluded");
        let d_cross = day_devs.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("cross-tz")).unwrap();
        assert_eq!(d_cross.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(100));
        assert_eq!(d_cross.get("today").and_then(|t| t.get("start")).and_then(Json::number), Some(cross_tz_start));
        // Once the cross-timezone device's own 24h local day elapses, it stops counting as today.
        let st_expired = day_live.status(false, false, None, None, false, false, cross_tz_start + 86401.0);
        let d_cross_exp = st_expired
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|d| d.get("id").and_then(Json::as_str) == Some("cross-tz"))
            .unwrap();
        assert!(d_cross_exp.get("today").is_none(), "expired cross-tz local day must be excluded");

        // 4. Watcher expires after 20s (163 + 21 = 184) -> back to normal 10s.
        let ra_back = live.on_heartbeat(mk("dev-a", "Node A", Some("rev1"), Some(true)), 184.0);
        assert_eq!(ra_back.mode, "normal");
        assert_eq!(ra_back.next, 10);

        // 5. fresh=1 asks a device whose usage is > 60 s old to upload again, at most once in five minutes however
        //    many visits ask (UX-30).
        let mut fresh_live = LiveState::new(10, 2, Vec::new());
        assert!(
            fresh_live.on_heartbeat(mk("dev-f", "Node F", Some("rev1"), Some(true)), 100.0).send_usage,
            "new revision"
        );
        fresh_live.on_usage("dev-f", "Node F", "linux", "x86_64", "6.0.37", Some("rev1".into()), None, 101.0);
        let _ = fresh_live.status(false, true, None, None, false, false, 200.0);
        assert!(
            !fresh_live.on_heartbeat(mk("dev-f", "Node F", Some("rev1"), Some(true)), 201.0).send_usage,
            "sent 101 s ago"
        );
        let _ = fresh_live.status(false, true, None, None, false, false, 405.0);
        assert!(fresh_live.on_heartbeat(mk("dev-f", "Node F", Some("rev1"), Some(true)), 406.0).send_usage, "5 min on");
        let _ = fresh_live.status(false, true, None, None, false, false, 420.0);
        assert!(
            !fresh_live.on_heartbeat(mk("dev-f", "Node F", Some("rev1"), Some(true)), 421.0).send_usage,
            "not again"
        );

        // 6. 100 consecutive heartbeats over 50 seconds -> SQLite writes <= 2!
        let mut db_writes = 0;
        for i in 0..100 {
            let r = live.on_heartbeat(mk("dev-burst", "Burst", Some("r"), Some(true)), 200.0 + i as f64 * 0.5);
            if r.persist_db {
                db_writes += 1;
            }
        }
        assert!(db_writes <= 2, "expected <= 2 DB writes for 100 heartbeats in 50s, got {db_writes}");

        // 7. Online timeouts: new-protocol dev-d (last_seen=163, next=10 -> timeout 35s) offline at 200s,
        //    while legacy dev-c (last_seen=150 -> timeout 300s) is still online at 200s and offline at 460s.
        let ov_200 = live.online_overlay(200.0);
        assert_eq!(ov_200.get("dev-d").map(|x| x.0), Some(false), "new protocol times out at ~35s");
        assert_eq!(ov_200.get("dev-c").map(|x| x.0), Some(true), "legacy device stays online up to 300s");
        let ov_460 = live.online_overlay(460.0);
        assert_eq!(ov_460.get("dev-c").map(|x| x.0), Some(false), "legacy device offline past 300s");
    }

    #[test]
    fn hub_live_day_handles_dst_day_lengths_and_cross_midnight_interleaving() {
        use starmeter_core::devices::range_is_fresh;
        use starmeter_core::range_usage::{Wall, next_local_midnight};

        let ts_in = |zone_name: &str, y: i64, m: i64, d: i64, h: i64, min: i64| -> (f64, f64, f64) {
            let z = jiff::tz::TimeZone::get(zone_name).unwrap();
            let start = Wall::date(y, m, d, &z).timestamp();
            let day_end = next_local_midnight(start, &z);
            let at =
                Wall { year: y, month: m, day: d, seconds: h * 3600 + min * 60, microsecond: 0, zone: z }.timestamp();
            (start, day_end, at)
        };

        let mk_hb = |id: &str,
                     day: &str,
                     start: Option<f64>,
                     day_end: Option<f64>,
                     tz: Option<&str>,
                     tokens: i64,
                     cost: f64| {
            HeartbeatPacket {
                device_id: id.into(),
                name: id.into(),
                os: "macos".into(),
                arch: "arm64".into(),
                version: "6.0.39".into(),
                state: Some("idle".into()),
                running_sessions: 0,
                active_tools: Vec::new(),
                output_rate: 0.0,
                tool_rates: BTreeMap::new(),
                today: Some(TodaySummary {
                    day: day.into(),
                    start,
                    day_end,
                    tz: tz.map(String::from),
                    tokens,
                    output_tokens: 10,
                    cost_usd: Some(cost),
                    requests: 5,
                }),
                today_outputs: BTreeMap::new(),
                today_sample_at: None,
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: Some(true),
                live_reason: None,
            }
        };

        // 1. New York 23h spring-forward day (2026-03-08): 23:55 report must expire by next day 00:30.
        let (ny_spr_start, ny_spr_end, ny_spr_2355) = ts_in("America/New_York", 2026, 3, 8, 23, 55);
        assert_eq!((ny_spr_end - ny_spr_start) as i64, 23 * 3600);
        let (_, _, ny_next_0030) = ts_in("America/New_York", 2026, 3, 9, 0, 30);
        let spr_entry = object! { "day" => "2026-03-08", "start" => ny_spr_start, "dayEnd" => ny_spr_end, "tz" => "America/New_York" };
        assert!(range_is_fresh(&spr_entry, "today", ny_spr_2355, ny_spr_2355 + 60.0));
        assert!(!range_is_fresh(&spr_entry, "today", ny_spr_2355, ny_next_0030));

        let mut dst_live = LiveState::new(10, 2, Vec::new());
        dst_live.on_heartbeat(
            mk_hb(
                "ny-spring",
                "2026-03-08",
                Some(ny_spr_start),
                Some(ny_spr_end),
                Some("America/New_York"),
                9000,
                90.0,
            ),
            ny_spr_2355,
        );
        let st_spr_next = dst_live.status(false, false, None, None, false, false, ny_next_0030);
        let ny_spr_row = st_spr_next
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|d| d.get("id").and_then(Json::as_str) == Some("ny-spring"))
            .unwrap();
        assert!(ny_spr_row.get("today").is_none(), "23h DST day must end at local midnight, not +24h");

        // 2. New York 25h fall-back day (2026-11-01): 23:30 is still today!
        let (ny_fall_start, ny_fall_end, ny_fall_2330) = ts_in("America/New_York", 2026, 11, 1, 23, 30);
        assert_eq!((ny_fall_end - ny_fall_start) as i64, 25 * 3600);
        let fall_entry = object! { "day" => "2026-11-01", "start" => ny_fall_start, "dayEnd" => ny_fall_end, "tz" => "America/New_York" };
        assert!(range_is_fresh(&fall_entry, "today", ny_fall_2330 - 60.0, ny_fall_2330));
        dst_live.on_heartbeat(
            mk_hb("ny-fall", "2026-11-01", Some(ny_fall_start), Some(ny_fall_end), Some("America/New_York"), 100, 1.0),
            ny_fall_2330 - 30.0,
        );
        let st_fall = dst_live.status(false, false, None, None, false, false, ny_fall_2330);
        let ny_fall_row = st_fall
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|d| d.get("id").and_then(Json::as_str) == Some("ny-fall"))
            .unwrap();
        assert_eq!(ny_fall_row.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(100));
        assert_eq!(ny_fall_row.get("today").and_then(|t| t.get("dayEnd")).and_then(Json::number), Some(ny_fall_end));

        // 3. Lord Howe 24.5h half-hour DST day (2026-04-05): 23:50 is still today!
        let (lh_start, lh_end, lh_2350) = ts_in("Australia/Lord_Howe", 2026, 4, 5, 23, 50);
        assert_eq!((lh_end - lh_start) as i64, 24 * 3600 + 1800);
        let lh_entry =
            object! { "day" => "2026-04-05", "start" => lh_start, "dayEnd" => lh_end, "tz" => "Australia/Lord_Howe" };
        assert!(range_is_fresh(&lh_entry, "today", lh_2350 - 60.0, lh_2350));
        dst_live.on_heartbeat(
            mk_hb("lh-half", "2026-04-05", Some(lh_start), Some(lh_end), Some("Australia/Lord_Howe"), 100, 1.0),
            lh_2350 - 30.0,
        );
        let st_lh = dst_live.status(false, false, None, None, false, false, lh_2350);
        let lh_row = st_lh
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|d| d.get("id").and_then(Json::as_str) == Some("lh-half"))
            .unwrap();
        assert_eq!(lh_row.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(100));

        // 4. Cross-midnight interleaving (HUB-LIVE-DAY-1 part 2):
        // Taipei prev day 23:58 sends start-less $90 heartbeat; next day 00:02 uploads ONLY new usage (with or without `day`).
        // Neither path may keep or renew the stale $90 heartbeat!
        let (_, _, tpe_2358) = ts_in("Asia/Taipei", 2026, 12, 3, 23, 58);
        let (tpe_new_start, tpe_new_end, tpe_0002) = ts_in("Asia/Taipei", 2026, 12, 4, 0, 2);

        for with_day in [true, false] {
            let mut il = LiveState::new(10, 2, Vec::new());
            il.on_heartbeat(mk_hb("tpe-cross", "2026-12-03", None, None, None, 9000, 90.0), tpe_2358);
            il.on_usage(
                "tpe-cross",
                "Taipei",
                "macos",
                "arm64",
                "6.0.39",
                None,
                Some(live::UsageTodayWindow {
                    day: with_day.then(|| "2026-12-04".to_string()),
                    start: Some(tpe_new_start),
                    day_end: Some(tpe_new_end),
                    tz: Some("Asia/Taipei".into()),
                    summary: None,
                    sample_at: None,
                }),
                tpe_0002,
            );
            let st = il.status(false, false, None, None, false, false, tpe_0002 + 10.0);
            let row = st.get("devices").and_then(Json::as_array).unwrap()[0].as_object().unwrap();
            assert!(
                row.get("today").is_none(),
                "with_day={with_day}: old 23:58 $90 heartbeat must not survive 00:02 new-day usage"
            );
        }

        // Same-day heartbeat-then-usage AND usage-then-heartbeat (both with and without `day`) stay valid.
        let (_, _, tpe_0001) = ts_in("Asia/Taipei", 2026, 12, 4, 0, 1);
        for (hb_first, with_day) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut il = LiveState::new(10, 2, Vec::new());
            let win = live::UsageTodayWindow {
                day: with_day.then(|| "2026-12-04".to_string()),
                start: Some(tpe_new_start),
                day_end: Some(tpe_new_end),
                tz: Some("Asia/Taipei".into()),
                summary: None,
                sample_at: None,
            };
            if hb_first {
                il.on_heartbeat(mk_hb("tpe-same", "2026-12-04", None, None, None, 100, 1.0), tpe_0001);
                il.on_usage("tpe-same", "Taipei", "macos", "arm64", "6.0.39", None, Some(win), tpe_0002);
            } else {
                il.on_usage("tpe-same", "Taipei", "macos", "arm64", "6.0.39", None, Some(win), tpe_0001);
                il.on_heartbeat(mk_hb("tpe-same", "2026-12-04", None, None, None, 100, 1.0), tpe_0002);
            }
            let st = il.status(false, false, None, None, false, false, tpe_0002 + 10.0);
            let row = st.get("devices").and_then(Json::as_array).unwrap()[0].as_object().unwrap();
            assert_eq!(
                row.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer),
                Some(100),
                "hb_first={hb_first} with_day={with_day}: same-day reading must remain valid"
            );
        }
    }

    #[test]
    fn hub_restart_preserves_offline_state_today_usage_and_migrates_legacy_rows() {
        let dir = std::env::temp_dir().join(format!("starmeter-hub-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = HubStore::open(&dir).unwrap();
        let zone = jiff::tz::TimeZone::system();
        let now_ts = 1_800_050_000.0;
        let (today_start, _) = starmeter_core::range_usage::range_bounds("today", now_ts, &zone);
        let today_end = starmeter_core::range_usage::next_local_midnight(today_start, &zone);
        let today_day = starmeter_core::tally::local_day(today_start, &zone);
        let yest_day = starmeter_core::tally::local_day(today_start - 86400.0, &zone);

        let mut live1 = LiveState::new(10, 2, Vec::new());

        let mk_usage_payload = |id: &str, day: &str, start: f64, day_end: f64, tokens: i64| {
            object! {
                "schema" => 1,
                "device" => id,
                "name" => id,
                "ranges" => object! {
                    "today" => object! {
                        "day" => day,
                        "start" => start,
                        "dayEnd" => day_end,
                        "sources" => object! {
                            "claude" => object! {
                                "summary" => object! {
                                    "totalTokens" => tokens,
                                    "outputTokens" => 20,
                                    "requests" => 2,
                                    "estimatedCostUsd" => 1.0,
                                }
                            }
                        }
                    }
                }
            }
        };

        // 6 devices upload 100 tokens + new-protocol heartbeats at t = now_ts - 60 (offline by now_ts since 60 > 35s).
        let t_off = now_ts - 60.0;
        for i in 1..=6 {
            let id = format!("off-{i}");
            let payload = mk_usage_payload(&id, &today_day, today_start, today_end, 100);
            let win = store::extract_usage_today_window(&payload);
            store
                .upsert_usage(
                    &UsageInput {
                        device_id: id.clone(),
                        name: id.clone(),
                        os: "linux".into(),
                        arch: "amd64".into(),
                        version: "6.0.39".into(),
                        usage_payload: payload,
                        balances: None,
                        subscriptions: None,
                    },
                    t_off - 5.0,
                )
                .unwrap();
            live1.on_usage(&id, &id, "linux", "amd64", "6.0.39", None, win, t_off - 5.0);
            let r = live1.on_heartbeat(
                HeartbeatPacket {
                    device_id: id.clone(),
                    name: id.clone(),
                    os: "linux".into(),
                    arch: "amd64".into(),
                    version: "6.0.39".into(),
                    state: Some("idle".into()),
                    running_sessions: 0,
                    active_tools: Vec::new(),
                    output_rate: 0.0,
                    tool_rates: BTreeMap::new(),
                    today: Some(TodaySummary {
                        day: today_day.clone(),
                        start: Some(today_start),
                        day_end: Some(today_end),
                        tz: None,
                        tokens: 100,
                        output_tokens: 20,
                        cost_usd: Some(1.0),
                        requests: 2,
                    }),
                    today_outputs: BTreeMap::new(),
                    today_sample_at: None,
                    today_cached: false,
                    sent_at: None,
                    usage_rev: None,
                    live: Some(true),
                    live_reason: None,
                },
                t_off,
            );
            assert!(r.persist_db);
            store
                .upsert_heartbeat(
                    &HeartbeatInput {
                        device_id: id.clone(),
                        name: id,
                        os: "linux".into(),
                        arch: "amd64".into(),
                        version: "6.0.39".into(),
                        running_sessions: 0,
                        output_rate: 0.0,
                        active_tools: Vec::new(),
                        persist: Some(live1.heartbeat_persist(&format!("off-{i}"))),
                    },
                    t_off,
                )
                .unwrap();
        }

        // 1 device still online at now_ts - 5, and 1 yesterday expired device.
        let r_on = live1.on_heartbeat(
            HeartbeatPacket {
                device_id: "still-on".into(),
                name: "Still On".into(),
                os: "macos".into(),
                arch: "arm64".into(),
                version: "6.0.39".into(),
                state: Some("working".into()),
                running_sessions: 1,
                active_tools: vec!["claude".into()],
                output_rate: 12.0,
                tool_rates: BTreeMap::new(),
                today: Some(TodaySummary {
                    day: today_day.clone(),
                    start: Some(today_start),
                    day_end: Some(today_end),
                    tz: None,
                    tokens: 50,
                    output_tokens: 10,
                    cost_usd: Some(0.5),
                    requests: 1,
                }),
                today_outputs: BTreeMap::new(),
                today_sample_at: None,
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: Some(true),
                live_reason: None,
            },
            now_ts - 5.0,
        );
        assert!(r_on.persist_db);
        store
            .upsert_heartbeat(
                &HeartbeatInput {
                    device_id: "still-on".into(),
                    name: "Still On".into(),
                    os: "macos".into(),
                    arch: "arm64".into(),
                    version: "6.0.39".into(),
                    running_sessions: 1,
                    output_rate: 12.0,
                    active_tools: vec!["claude".into()],
                    persist: Some(live1.heartbeat_persist("still-on")),
                },
                now_ts - 5.0,
            )
            .unwrap();

        let yest_payload = mk_usage_payload("expired-yest", &yest_day, today_start - 86400.0, today_start, 9000);
        store
            .upsert_usage(
                &UsageInput {
                    device_id: "expired-yest".into(),
                    name: "Expired".into(),
                    os: "linux".into(),
                    arch: "amd64".into(),
                    version: "6.0.39".into(),
                    usage_payload: yest_payload,
                    balances: None,
                    subscriptions: None,
                },
                today_start - 3600.0,
            )
            .unwrap();

        // Confirm all 6 are offline BEFORE restart.
        let before = live1.status(false, false, None, None, false, false, now_ts);
        let before_devs = before.get("devices").and_then(Json::as_array).unwrap();
        for i in 1..=6 {
            let id = format!("off-{i}");
            let d = before_devs.iter().find(|x| x.get("id").and_then(Json::as_str) == Some(id.as_str())).unwrap();
            assert_eq!(d.get("online").and_then(Json::as_bool), Some(false));
            assert_eq!(d.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(100));
        }

        // Restart Hub reusing the same SQLite DB with ZERO new heartbeats.
        let store2 = HubStore::open(&dir).unwrap();
        let seeds = store2.seed_devices().unwrap();
        let mut live2 = LiveState::new(10, 2, seeds);
        let after = live2.status(false, false, None, None, false, false, now_ts + 2.0);
        let after_devs = after.get("devices").and_then(Json::as_array).unwrap();

        let mut restored_off_tokens = 0;
        for i in 1..=6 {
            let id = format!("off-{i}");
            let d = after_devs.iter().find(|x| x.get("id").and_then(Json::as_str) == Some(id.as_str())).unwrap();
            assert_eq!(d.get("online").and_then(Json::as_bool), Some(false), "{id} must stay offline after restart");
            let tok = d.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer).unwrap_or(0);
            assert_eq!(tok, 100, "{id} must keep same-day 100 tokens after restart");
            restored_off_tokens += tok;
        }
        assert_eq!(restored_off_tokens, 600);

        let d_on = after_devs.iter().find(|x| x.get("id").and_then(Json::as_str) == Some("still-on")).unwrap();
        assert_eq!(d_on.get("online").and_then(Json::as_bool), Some(true), "still-online device must stay online");
        assert_eq!(d_on.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(50));

        let d_exp = after_devs.iter().find(|x| x.get("id").and_then(Json::as_str) == Some("expired-yest")).unwrap();
        assert_eq!(d_exp.get("online").and_then(Json::as_bool), Some(false));
        assert!(d_exp.get("today").is_none(), "expired previous-day device must stay excluded after restart");

        // When only off-1 sends a new heartbeat, only off-1 becomes online; off-2..6 stay offline with 100 tokens.
        live2.on_heartbeat(
            HeartbeatPacket {
                device_id: "off-1".into(),
                name: "off-1".into(),
                os: "linux".into(),
                arch: "amd64".into(),
                version: "6.0.39".into(),
                state: Some("idle".into()),
                running_sessions: 0,
                active_tools: Vec::new(),
                output_rate: 0.0,
                tool_rates: BTreeMap::new(),
                today: None,
                today_outputs: BTreeMap::new(),
                today_sample_at: None,
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: Some(true),
                live_reason: None,
            },
            now_ts + 5.0,
        );
        let after_one = live2.status(false, false, None, None, false, false, now_ts + 6.0);
        let one_devs = after_one.get("devices").and_then(Json::as_array).unwrap();
        let d1 = one_devs.iter().find(|x| x.get("id").and_then(Json::as_str) == Some("off-1")).unwrap();
        assert_eq!(d1.get("online").and_then(Json::as_bool), Some(true));
        assert_eq!(d1.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(100));
        let d2 = one_devs.iter().find(|x| x.get("id").and_then(Json::as_str) == Some("off-2")).unwrap();
        assert_eq!(d2.get("online").and_then(Json::as_bool), Some(false));
        assert_eq!(d2.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(100));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_calendar_ranges_support_30d_and_dst_boundaries_across_overview_and_snapshot() {
        use starmeter_core::range_usage::{Wall, range_bounds};

        let dir = std::env::temp_dir().join(format!("starmeter-hub-cal-ranges-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = HubStore::open(&dir).unwrap();

        let mk_sources = || {
            object! {
                "claude" => object! {
                    "summary" => object! {
                        "totalTokens" => 321,
                        "inputTokens" => 200,
                        "outputTokens" => 121,
                        "requests" => 3,
                        "estimatedCostUsd" => 1.5,
                    }
                }
            }
        };

        // Test 3 zones: normal UTC, NY 25h fall-back day (2026-11-01 23:59:59), Lord Howe 24.5h fall-back (2026-04-05 23:59:59).
        for (idx, (tz_name, y, m, d)) in
            [("UTC", 2026, 6, 15), ("America/New_York", 2026, 11, 1), ("Australia/Lord_Howe", 2026, 4, 5)]
                .into_iter()
                .enumerate()
        {
            let zone = jiff::tz::TimeZone::get(tz_name).unwrap();
            let before_midnight = Wall {
                year: y,
                month: m,
                day: d,
                seconds: 23 * 3600 + 59 * 60 + 59,
                microsecond: 0,
                zone: zone.clone(),
            }
            .timestamp();
            let after_midnight = before_midnight + 3.0;
            let dev_id = format!("cal-{idx}");
            let mut ranges = starmeter_core::json::Object::new();
            for key in ["today", "yesterday", "7d", "30d", "week", "month"] {
                let (s, _) = range_bounds(key, before_midnight - 30.0, &zone);
                ranges.insert(
                    key,
                    object! {
                        "start" => s,
                        "end" => before_midnight - 30.0,
                        "day" => starmeter_core::tally::local_day(s, &zone),
                        "tz" => tz_name,
                        "sources" => mk_sources(),
                    },
                );
            }
            store
                .upsert_usage(
                    &UsageInput {
                        device_id: dev_id.clone(),
                        name: dev_id.clone(),
                        os: "macos".into(),
                        arch: "arm64".into(),
                        version: "6.0.39".into(),
                        usage_payload: object! {
                            "schema" => 1,
                            "device" => dev_id.as_str(),
                            "name" => dev_id.as_str(),
                            "updatedAt" => before_midnight - 30.0,
                            "ranges" => ranges,
                        },
                        balances: None,
                        subscriptions: None,
                    },
                    before_midnight - 30.0,
                )
                .unwrap();

            // At 23:59:59 local time on normal, 25h, and 24.5h days: ALL 6 ranges must return 321 tokens & $1.50!
            for key in ["today", "yesterday", "7d", "30d", "week", "month"] {
                let ov = store.overview(key, Some(&dev_id), before_midnight, None).unwrap();
                let tot = ov.get("summary").and_then(Json::as_object).unwrap();
                assert_eq!(
                    tot.get("tokens").and_then(Json::integer),
                    Some(321),
                    "{tz_name} {key} overview must count 321 at 23:59:59"
                );
                let snap = store.snapshot(key, "tool", Some(&dev_id), before_midnight, None, |_| None).unwrap();
                let provs = snap.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap();
                assert_eq!(provs.len(), 1, "{tz_name} {key} snapshot must include claude at 23:59:59");
                assert_eq!(provs[0].get("tokens").and_then(Json::number), Some(321.0));
                assert_eq!(provs[0].get("cost").and_then(Json::number), Some(1.5));
            }
            // Past local midnight (00:00:02 next day) the day's `today` is this computer's yesterday (UX-1); `yesterday`
            // itself and the rolling ranges expire (these sources keep no days, so 7d and 30d can't lose their first).
            let ov = store.overview("yesterday", Some(&dev_id), after_midnight, None).unwrap();
            let tot = ov.get("summary").and_then(Json::as_object).unwrap();
            assert_eq!(tot.get("tokens").and_then(Json::integer), Some(321), "{tz_name} today counts as yesterday");
            for key in ["today", "7d", "30d"] {
                let ov = store.overview(key, Some(&dev_id), after_midnight, None).unwrap();
                let tot = ov.get("summary").and_then(Json::as_object).unwrap();
                assert_eq!(
                    tot.get("tokens").and_then(Json::integer),
                    Some(0),
                    "{tz_name} {key} must expire past local midnight"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_live_day_taipei_legacy_delayed_and_early_heartbeats_and_sample_order() {
        use starmeter_core::range_usage::{Wall, next_local_midnight};

        let z_tpe = jiff::tz::TimeZone::get("Asia/Taipei").unwrap();
        let d3_start = Wall::date(2026, 12, 3, &z_tpe).timestamp();
        let d3_end = next_local_midnight(d3_start, &z_tpe);
        let d4_start = d3_end;
        let d4_end = next_local_midnight(d4_start, &z_tpe);
        let t_0001 = d4_start + 60.0;
        let t_0003 = d4_start + 180.0;

        // Case 1 (HUB-LIVE-DAY-1 reopened #1): usage has start + tz (NO day), 100 Token / $1; then a delayed
        // heartbeat arrives with yesterday's day ("2026-12-03") and NO start (9000 Token / $90). Must keep 100/$1!
        let mut live1 = LiveState::new(10, 2, Vec::new());
        live1.on_usage(
            "tpe-1",
            "Taipei 1",
            "macos",
            "arm64",
            "6.0.39",
            None,
            Some(live::UsageTodayWindow {
                day: None,
                start: Some(d4_start),
                day_end: Some(d4_end),
                tz: Some("Asia/Taipei".into()),
                summary: Some(TodaySummary {
                    day: String::new(),
                    start: Some(d4_start),
                    day_end: Some(d4_end),
                    tz: Some("Asia/Taipei".into()),
                    tokens: 100,
                    output_tokens: 20,
                    cost_usd: Some(1.0),
                    requests: 2,
                }),
                sample_at: Some(t_0001),
            }),
            t_0001,
        );
        live1.on_heartbeat(
            HeartbeatPacket {
                device_id: "tpe-1".into(),
                name: "Taipei 1".into(),
                os: "macos".into(),
                arch: "arm64".into(),
                version: "6.0.39".into(),
                state: Some("idle".into()),
                running_sessions: 0,
                active_tools: Vec::new(),
                output_rate: 0.0,
                tool_rates: BTreeMap::new(),
                today: Some(TodaySummary {
                    day: "2026-12-03".into(),
                    start: None,
                    day_end: None,
                    tz: None,
                    tokens: 9000,
                    output_tokens: 1000,
                    cost_usd: Some(90.0),
                    requests: 90,
                }),
                today_outputs: BTreeMap::new(),
                today_sample_at: None,
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: Some(true),
                live_reason: None,
            },
            t_0003,
        );
        let st1 = live1.status(false, false, None, None, false, false, t_0003 + 5.0);
        let r1 = st1.get("devices").and_then(Json::as_array).unwrap()[0].as_object().unwrap();
        assert_eq!(r1.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(100));

        // Case 2 (HUB-LIVE-DAY-1 reopened #2): previous day's usage has Taipei tz (with or without day); at 00:01 on
        // new day (before new usage uploads), a start-less new-day heartbeat with 9000 tokens MUST show immediately!
        for prev_with_day in [true, false] {
            let mut live2 = LiveState::new(10, 2, Vec::new());
            live2.on_usage(
                "tpe-2",
                "Taipei 2",
                "macos",
                "arm64",
                "6.0.39",
                None,
                Some(live::UsageTodayWindow {
                    day: prev_with_day.then(|| "2026-12-03".to_string()),
                    start: Some(d3_start),
                    day_end: Some(d3_end),
                    tz: Some("Asia/Taipei".into()),
                    summary: Some(TodaySummary {
                        day: if prev_with_day { "2026-12-03".to_string() } else { String::new() },
                        start: Some(d3_start),
                        day_end: Some(d3_end),
                        tz: Some("Asia/Taipei".into()),
                        tokens: 50,
                        output_tokens: 5,
                        cost_usd: Some(0.5),
                        requests: 1,
                    }),
                    sample_at: Some(d3_end - 120.0),
                }),
                d3_end - 120.0,
            );
            live2.on_heartbeat(
                HeartbeatPacket {
                    device_id: "tpe-2".into(),
                    name: "Taipei 2".into(),
                    os: "macos".into(),
                    arch: "arm64".into(),
                    version: "6.0.39".into(),
                    state: Some("working".into()),
                    running_sessions: 1,
                    active_tools: vec!["claude".into()],
                    output_rate: 10.0,
                    tool_rates: BTreeMap::new(),
                    today: Some(TodaySummary {
                        day: "2026-12-04".into(),
                        start: None,
                        day_end: None,
                        tz: None,
                        tokens: 9000,
                        output_tokens: 500,
                        cost_usd: Some(90.0),
                        requests: 90,
                    }),
                    today_outputs: BTreeMap::new(),
                    today_sample_at: None,
                    today_cached: false,
                    sent_at: None,
                    usage_rev: None,
                    live: Some(true),
                    live_reason: None,
                },
                t_0001,
            );
            let st2 = live2.status(false, false, None, None, false, false, t_0001 + 5.0);
            let r2 = st2.get("devices").and_then(Json::as_array).unwrap()[0].as_object().unwrap();
            assert_eq!(
                r2.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer),
                Some(9000),
                "prev_with_day={prev_with_day}: new-day 00:01 heartbeat must display before new usage uploads"
            );
        }

        // Case 3 (HUB-LIVE-SAMPLE-1): newer heartbeat (950/$9.50 at t=1000) vs older usage (200/$2 with end/updatedAt=760)
        // arriving later at t=1005 -> keeps 950 live AND across restart; genuinely newer usage at t=1020 (880) updates!
        let dir = std::env::temp_dir().join(format!("starmeter-hub-sample-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = HubStore::open(&dir).unwrap();
        let t_hb = d4_start + 1000.0;
        let t_old_sample = t_hb - 240.0;
        let mut live3 = LiveState::new(10, 2, Vec::new());
        let r_hb = live3.on_heartbeat(
            HeartbeatPacket {
                device_id: "sample-dev".into(),
                name: "Sample".into(),
                os: "macos".into(),
                arch: "arm64".into(),
                version: "6.0.39".into(),
                state: Some("idle".into()),
                running_sessions: 0,
                active_tools: Vec::new(),
                output_rate: 0.0,
                tool_rates: BTreeMap::new(),
                today: Some(TodaySummary {
                    day: "2026-12-04".into(),
                    start: Some(d4_start),
                    day_end: Some(d4_end),
                    tz: Some("Asia/Taipei".into()),
                    tokens: 950,
                    output_tokens: 100,
                    cost_usd: Some(9.5),
                    requests: 10,
                }),
                today_outputs: BTreeMap::new(),
                today_sample_at: Some(t_hb),
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: Some(true),
                live_reason: None,
            },
            t_hb,
        );
        assert!(r_hb.persist_db);
        store
            .upsert_heartbeat(
                &HeartbeatInput {
                    device_id: "sample-dev".into(),
                    name: "Sample".into(),
                    os: "macos".into(),
                    arch: "arm64".into(),
                    version: "6.0.39".into(),
                    running_sessions: 0,
                    output_rate: 0.0,
                    active_tools: Vec::new(),
                    persist: Some(live3.heartbeat_persist("sample-dev")),
                },
                t_hb,
            )
            .unwrap();
        let old_payload = object! {
            "schema" => 1, "device" => "sample-dev", "name" => "Sample", "updatedAt" => t_old_sample,
            "ranges" => object! {
                "today" => object! {
                    "day" => "2026-12-04", "start" => d4_start, "dayEnd" => d4_end, "end" => t_old_sample, "tz" => "Asia/Taipei",
                    "sources" => object! { "claude" => object! { "summary" => object! { "totalTokens" => 200, "outputTokens" => 20, "requests" => 2, "estimatedCostUsd" => 2.0 } } }
                }
            }
        };
        let old_win = store::extract_usage_today_window(&old_payload);
        store
            .upsert_usage(
                &UsageInput {
                    device_id: "sample-dev".into(),
                    name: "Sample".into(),
                    os: "macos".into(),
                    arch: "arm64".into(),
                    version: "6.0.39".into(),
                    usage_payload: old_payload,
                    balances: None,
                    subscriptions: None,
                },
                t_hb + 5.0,
            )
            .unwrap();
        live3.on_usage("sample-dev", "Sample", "macos", "arm64", "6.0.39", None, old_win, t_hb + 5.0);
        let st_live = live3.status(false, false, None, None, false, false, t_hb + 6.0);
        assert_eq!(
            st_live.get("devices").and_then(Json::as_array).unwrap()[0]
                .get("today")
                .and_then(|t| t.get("tokens"))
                .and_then(Json::integer),
            Some(950),
            "stale snapshot arriving after newer heartbeat must not regress tokens"
        );
        // Restart check: still 950!
        let mut live3_restarted = LiveState::new(10, 2, store.seed_devices().unwrap());
        let st_re = live3_restarted.status(false, false, None, None, false, false, t_hb + 8.0);
        assert_eq!(
            st_re.get("devices").and_then(Json::as_array).unwrap()[0]
                .get("today")
                .and_then(|t| t.get("tokens"))
                .and_then(Json::integer),
            Some(950),
            "restarted hub must still keep newer 950 reading"
        );
        // Genuinely newer usage sample (t_hb + 20) correcting downward to 880 MUST take effect!
        let newer_payload = object! {
            "schema" => 1, "device" => "sample-dev", "name" => "Sample", "updatedAt" => t_hb + 20.0,
            "ranges" => object! {
                "today" => object! {
                    "day" => "2026-12-04", "start" => d4_start, "dayEnd" => d4_end, "end" => t_hb + 20.0, "tz" => "Asia/Taipei",
                    "sources" => object! { "claude" => object! { "summary" => object! { "totalTokens" => 880, "outputTokens" => 80, "requests" => 9, "estimatedCostUsd" => 8.8 } } }
                }
            }
        };
        let newer_win = store::extract_usage_today_window(&newer_payload);
        live3_restarted.on_usage("sample-dev", "Sample", "macos", "arm64", "6.0.39", None, newer_win, t_hb + 21.0);
        let st_corr = live3_restarted.status(false, false, None, None, false, false, t_hb + 22.0);
        assert_eq!(
            st_corr.get("devices").and_then(Json::as_array).unwrap()[0]
                .get("today")
                .and_then(|t| t.get("tokens"))
                .and_then(Json::integer),
            Some(880),
            "genuinely newer sample must update corrected count"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_live_restart_keeps_active_2s_live_device_and_concurrent_writes_preserve_live_off() {
        let dir = std::env::temp_dir().join(format!("starmeter-hub-live-conc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(HubStore::open(&dir).unwrap());
        let zone = jiff::tz::TimeZone::system();
        let t0 = 1_800_050_000.0;
        let (today_start, _) = starmeter_core::range_usage::range_bounds("today", t0, &zone);
        let today_end = starmeter_core::range_usage::next_local_midnight(today_start, &zone);
        let today_day = starmeter_core::tally::local_day(today_start, &zone);

        // 1. HUB-LIVE-RESTART-1 reopened: live-mode 2s device climbing 100 -> 180 over 16s + offline control device.
        let mut live1 = LiveState::new(10, 2, Vec::new());
        let _ = live1.status(true, false, None, None, false, false, t0);
        // Offline control device stops at t0 - 20 (offline by t0 + 16 since 36 > 11).
        let r_ctl = live1.on_heartbeat(
            HeartbeatPacket {
                device_id: "ctl-off".into(),
                name: "Ctl Off".into(),
                os: "linux".into(),
                arch: "amd64".into(),
                version: "6.0.39".into(),
                state: Some("idle".into()),
                running_sessions: 0,
                active_tools: Vec::new(),
                output_rate: 0.0,
                tool_rates: BTreeMap::new(),
                today: Some(TodaySummary {
                    day: today_day.clone(),
                    start: Some(today_start),
                    day_end: Some(today_end),
                    tz: None,
                    tokens: 100,
                    output_tokens: 10,
                    cost_usd: Some(1.0),
                    requests: 1,
                }),
                today_outputs: BTreeMap::new(),
                today_sample_at: Some(t0 - 20.0),
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: Some(true),
                live_reason: None,
            },
            t0 - 20.0,
        );
        assert!(r_ctl.persist_db);
        store
            .upsert_heartbeat(
                &HeartbeatInput {
                    device_id: "ctl-off".into(),
                    name: "Ctl Off".into(),
                    os: "linux".into(),
                    arch: "amd64".into(),
                    version: "6.0.39".into(),
                    running_sessions: 0,
                    output_rate: 0.0,
                    active_tools: Vec::new(),
                    persist: Some(live1.heartbeat_persist("ctl-off")),
                },
                t0 - 20.0,
            )
            .unwrap();

        for step in 0..=8 {
            let ts = t0 + (step as f64) * 2.0;
            let tok = 100 + step * 10;
            let _ = live1.status(true, false, None, None, false, false, ts);
            let r = live1.on_heartbeat(
                HeartbeatPacket {
                    device_id: "live-2s".into(),
                    name: "Live 2s".into(),
                    os: "macos".into(),
                    arch: "arm64".into(),
                    version: "6.0.39".into(),
                    state: Some("working".into()),
                    running_sessions: 1,
                    active_tools: vec!["claude".into()],
                    output_rate: 20.0,
                    tool_rates: BTreeMap::new(),
                    today: Some(TodaySummary {
                        day: today_day.clone(),
                        start: Some(today_start),
                        day_end: Some(today_end),
                        tz: None,
                        tokens: tok,
                        output_tokens: 10,
                        cost_usd: Some(tok as f64 / 100.0),
                        requests: step + 1,
                    }),
                    today_outputs: BTreeMap::new(),
                    today_sample_at: Some(ts),
                    today_cached: false,
                    sent_at: None,
                    usage_rev: None,
                    live: Some(true),
                    live_reason: None,
                },
                ts,
            );
            if r.persist_db {
                store
                    .upsert_heartbeat(
                        &HeartbeatInput {
                            device_id: "live-2s".into(),
                            name: "Live 2s".into(),
                            os: "macos".into(),
                            arch: "arm64".into(),
                            version: "6.0.39".into(),
                            running_sessions: 1,
                            output_rate: 20.0,
                            active_tools: vec!["claude".into()],
                            persist: Some(live1.heartbeat_persist("live-2s")),
                        },
                        ts,
                    )
                    .unwrap();
            }
        }
        // Restart at t0 + 17s: live-2s MUST stay online AND show 180; ctl-off MUST stay offline!
        let mut live2 = LiveState::new(10, 2, store.seed_devices().unwrap());
        let st_re = live2.status(false, false, None, None, false, false, t0 + 17.0);
        let devs_re = st_re.get("devices").and_then(Json::as_array).unwrap();
        let d_live = devs_re.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("live-2s")).unwrap();
        assert_eq!(d_live.get("online").and_then(Json::as_bool), Some(true), "active 2s live device must stay online");
        assert_eq!(d_live.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(180));
        let d_ctl = devs_re.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("ctl-off")).unwrap();
        assert_eq!(
            d_ctl.get("online").and_then(Json::as_bool),
            Some(false),
            "offline control device must stay offline"
        );

        // 2. HUB-LIVE-WRITE-1: 12 devices concurrently write live-disabled heartbeats + full usage uploads across threads.
        let mut handles = Vec::new();
        for i in 0..12 {
            let s1 = Arc::clone(&store);
            let s2 = Arc::clone(&store);
            let id = format!("conc-{i}");
            let id2 = id.clone();
            let day = today_day.clone();
            handles.push(std::thread::spawn(move || {
                s1.upsert_heartbeat(
                    &HeartbeatInput {
                        device_id: id.clone(),
                        name: id,
                        os: "linux".into(),
                        arch: "amd64".into(),
                        version: "6.0.39".into(),
                        running_sessions: 0,
                        output_rate: 0.0,
                        active_tools: Vec::new(),
                        persist: Some(live::HeartbeatPersist {
                            protocol_new: true,
                            live_capable: false,
                            live_reason: Some("disabled".into()),
                            last_next: 10,
                            today: None,
                            today_at: 0.0,
                            today_sample_at: 0.0,
                        }),
                    },
                    t0 + 20.0,
                )
                .unwrap();
            }));
            handles.push(std::thread::spawn(move || {
                s2.upsert_usage(
                    &UsageInput {
                        device_id: id2.clone(),
                        name: id2.clone(),
                        os: "linux".into(),
                        arch: "amd64".into(),
                        version: "6.0.39".into(),
                        usage_payload: object! {
                            "schema" => 1, "device" => id2.as_str(), "name" => id2.as_str(), "updatedAt" => t0 + 20.0,
                            "ranges" => object! {
                                "today" => object! {
                                    "day" => day.as_str(), "start" => today_start, "dayEnd" => today_end, "end" => t0 + 20.0,
                                    "sources" => object! { "claude" => object! { "summary" => object! { "totalTokens" => 123, "requests" => 1, "estimatedCostUsd" => 0.5 } } }
                                }
                            }
                        },
                        balances: None,
                        subscriptions: None,
                    },
                    t0 + 20.0,
                )
                .unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let mut live3 = LiveState::new(10, 2, store.seed_devices().unwrap());
        let st_conc = live3.status(false, false, None, None, false, false, t0 + 22.0);
        let conc_devs = st_conc.get("devices").and_then(Json::as_array).unwrap();
        for i in 0..12 {
            let id = format!("conc-{i}");
            let d = conc_devs.iter().find(|x| x.get("id").and_then(Json::as_str) == Some(id.as_str())).unwrap();
            assert_eq!(
                d.get("live").and_then(Json::as_str),
                Some("off"),
                "{id} must stay live=off after concurrent write"
            );
            assert_eq!(d.get("liveReason").and_then(Json::as_str), Some("disabled"), "{id} must keep liveReason");
            assert_eq!(d.get("today").and_then(|t| t.get("tokens")).and_then(Json::integer), Some(123));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_curve_samples_carry_cumulative_output_and_per_tool_outputs_and_tolerate_legacy() {
        let mut live = LiveState::new(10, 2, Vec::new());
        // New client reports both `today.outputTokens` and per-tool `today.outputs`.
        live.on_heartbeat(
            HeartbeatPacket {
                device_id: "new-mac".into(),
                name: "Mac".into(),
                os: "macos".into(),
                arch: "aarch64".into(),
                version: "6.0.42".into(),
                state: Some("working".into()),
                running_sessions: 1,
                active_tools: vec!["claude".into(), "codex".into()],
                output_rate: 120.0,
                tool_rates: BTreeMap::from([("claude".into(), 80.0), ("codex".into(), 40.0)]),
                today: Some(TodaySummary {
                    day: "2026-12-05".into(),
                    start: None,
                    day_end: None,
                    tz: None,
                    tokens: 50_000,
                    output_tokens: 1_500,
                    cost_usd: Some(0.5),
                    requests: 3,
                }),
                today_outputs: BTreeMap::from([("claude".into(), 1_000), ("codex".into(), 500)]),
                today_sample_at: None,
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: Some(true),
                live_reason: None,
            },
            1_000.0,
        );
        // Legacy client omits `today.outputs` (only sends aggregate `today.outputTokens`).
        live.on_heartbeat(
            HeartbeatPacket {
                device_id: "old-linux".into(),
                name: "Linux".into(),
                os: "linux".into(),
                arch: "x86_64".into(),
                version: "6.0.35".into(),
                state: Some("working".into()),
                running_sessions: 1,
                active_tools: vec!["claude".into()],
                output_rate: 30.0,
                tool_rates: BTreeMap::new(),
                today: Some(TodaySummary {
                    day: "2026-12-05".into(),
                    start: None,
                    day_end: None,
                    tz: None,
                    tokens: 10_000,
                    output_tokens: 300,
                    cost_usd: Some(0.1),
                    requests: 1,
                }),
                today_outputs: BTreeMap::new(),
                today_sample_at: None,
                today_cached: false,
                sent_at: None,
                usage_rev: None,
                live: None,
                live_reason: None,
            },
            1_002.0,
        );

        let st = live.status(true, false, None, None, false, false, 1_003.0);
        let points = st.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).expect("samples.points");
        assert_eq!(points.len(), 2);

        let new_pt = points.iter().find(|p| p.get("device").and_then(Json::as_str) == Some("new-mac")).unwrap();
        assert_eq!(new_pt.get("output").and_then(Json::integer), Some(1_500));
        let new_outputs = new_pt.get("outputs").and_then(Json::as_object).expect("new-mac outputs map");
        assert_eq!(new_outputs.get("claude").and_then(Json::integer), Some(1_000));
        assert_eq!(new_outputs.get("codex").and_then(Json::integer), Some(500));

        let old_pt = points.iter().find(|p| p.get("device").and_then(Json::as_str) == Some("old-linux")).unwrap();
        assert_eq!(old_pt.get("output").and_then(Json::integer), Some(300));
        assert!(old_pt.get("outputs").is_none(), "legacy client without outputs omits outputs key");

        // When watch=0, samples are still omitted.
        let st_no_watch = live.status(false, false, None, None, false, false, 1_004.0);
        assert!(st_no_watch.get("samples").is_none());
    }

    #[test]
    fn logo1_hub_serves_manifest_and_app_icons_without_auth() {
        // Verify hub_index_html transforms the shared index.html cleanly.
        let sample_index = r#"<!doctype html><head><title>Starmeter</title>
<link rel="icon" href="/favicon.svg" type="image/svg+xml" />
<meta name="apple-mobile-web-app-title" content="Starmeter" />
</head><body></body>"#;
        let transformed = hub_index_html(sample_index);
        assert!(transformed.contains(r#"<meta name="apple-mobile-web-app-title" content="Starmeter Hub" />"#));
        assert!(transformed.contains(r#"<link rel="manifest" href="/manifest.webmanifest" />"#));
        assert!(transformed.contains(r#"<meta name="starmeter-hub" content="1" />"#));

        // Spin up an authenticated Hub server (with view_token set) and confirm icons + manifest require no auth.
        let dir = std::env::temp_dir().join(format!("starmeter-hub-logo1-{}", runtime::random_hex(6)));
        let _ = std::fs::remove_dir_all(&dir);
        let store = HubStore::open(&dir).unwrap();
        let state = Arc::new(ServerState {
            live: Mutex::new(LiveState::new(10, 2, Vec::new())),
            live_wake: std::sync::Condvar::new(),
            store,
            agent_token: "agent-secret-token-123456".to_string(),
            view_token: Some("view-secret-password".to_string()),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state_bg = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let s = Arc::clone(&state_bg);
                std::thread::spawn(move || handle(&s, stream));
            }
        });

        let get_raw = |path: &str| -> (u16, String, Vec<u8>) {
            let mut conn = TcpStream::connect(addr).unwrap();
            let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            conn.write_all(req.as_bytes()).unwrap();
            let mut raw = Vec::new();
            conn.read_to_end(&mut raw).unwrap();
            let split = find_header_end(&raw).expect("http header end");
            let head = String::from_utf8_lossy(&raw[..split.0]).into_owned();
            let status = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse::<u16>().unwrap();
            (status, head, raw[split.1..].to_vec())
        };

        // GET / injects manifest & Starmeter Hub title even when view_token is set.
        let (st, head, body) = get_raw("/");
        assert_eq!(st, 200);
        assert!(head.to_ascii_lowercase().contains("text/html"));
        let html = String::from_utf8_lossy(&body);
        assert!(html.contains(r#"<link rel="manifest" href="/manifest.webmanifest" />"#));
        assert!(html.contains(r#"content="Starmeter Hub""#));

        // GET /manifest.webmanifest returns 200 application/manifest+json with valid JSON and all 3 icons.
        let (st, head, body) = get_raw("/manifest.webmanifest");
        assert_eq!(st, 200);
        assert!(head.to_ascii_lowercase().contains("application/manifest+json"));
        let parsed = Json::parse(&body).expect("manifest json");
        assert_eq!(parsed.get("name").and_then(Json::as_str), Some("Starmeter Hub"));
        assert_eq!(parsed.get("short_name").and_then(Json::as_str), Some("Starmeter Hub"));
        assert_eq!(parsed.get("display").and_then(Json::as_str), Some("standalone"));
        assert_eq!(parsed.get("background_color").and_then(Json::as_str), Some("#050A24"));
        assert_eq!(parsed.get("theme_color").and_then(Json::as_str), Some("#1F3A7A"));
        let icons = parsed.get("icons").and_then(Json::as_array).expect("manifest icons");
        assert_eq!(icons.len(), 3);

        // When frontend dist was built into this binary, every icon file resolves 200 with exact MIME type without auth.
        if assets::ui_asset("/index.html").is_some() {
            for (path, mime, magic) in [
                ("/favicon.svg", "image/svg+xml", b"<svg" as &[u8]),
                ("/favicon-32.png", "image/png", b"\x89PNG"),
                ("/apple-touch-icon.png", "image/png", b"\x89PNG"),
                ("/icon-192.png", "image/png", b"\x89PNG"),
                ("/icon-512.png", "image/png", b"\x89PNG"),
                ("/icon-maskable-512.png", "image/png", b"\x89PNG"),
            ] {
                let (st, head, body) = get_raw(path);
                assert_eq!(st, 200, "expected 200 for {path}");
                assert!(head.to_ascii_lowercase().contains(mime), "expected {mime} for {path}, got {head}");
                assert!(body.starts_with(magic), "expected valid payload for {path}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn heartbeat_tool_keys_enforce_short_lowercase_format() {
        assert!(is_safe_tool_key("claude"));
        assert!(is_safe_tool_key("deepseek-harness"));
        assert!(is_safe_tool_key("qoder2"));
        assert!(!is_safe_tool_key(""));
        assert!(!is_safe_tool_key("Claude"));
        assert!(!is_safe_tool_key("claude/../../etc"));
        assert!(!is_safe_tool_key(&"a".repeat(33)));
    }
}
