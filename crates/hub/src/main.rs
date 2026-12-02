//! Starmeter Hub: self-hosted lightweight multi-machine aggregation server (Komari-style probe receiver + Web UI).
//!
//! Runs as a single dependency-free binary backed by SQLite (`hub.sqlite3`):
//! - Agents (macOS/Windows/Linux desktop Starmeter or headless Linux `starmeter agent`) push periodic heartbeats
//!   (`POST /api/v1/heartbeat`) and sanitized range usage (`POST /api/v1/usage`) with `Authorization: Bearer <AGENT_TOKEN>`.
//! - Users open the embedded midnight Web dashboard (`GET /`) or pull `/api/v1/overview`, `/api/v1/devices`,
//!   and `/api/v1/widget` (optionally gated by `STARMETER_HUB_VIEW_TOKEN`).

mod store;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use starmeter_core::json::Json;
use starmeter_core::object;
use starmeter_core::runtime::{self, now};
use store::{HeartbeatInput, HubStore, UsageInput};

const WEB_HTML: &str = include_str!("web.html");
const MAX_BODY_BYTES: usize = 4 << 20;

#[derive(Clone)]
struct Config {
    listen: String,
    data_dir: PathBuf,
    agent_token: String,
    view_token: Option<String>,
}

struct ServerState {
    store: HubStore,
    agent_token: String,
    view_token: Option<String>,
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

fn parse_args() -> Result<Option<Config>, String> {
    let mut listen = std::env::var("STARMETER_HUB_LISTEN").unwrap_or_else(|_| "0.0.0.0:9870".into());
    let mut data_dir =
        PathBuf::from(std::env::var("STARMETER_HUB_DATA").unwrap_or_else(|_| "./starmeter-hub-data".into()));
    let mut agent_token = std::env::var("STARMETER_HUB_AGENT_TOKEN").unwrap_or_default();
    let mut view_token = std::env::var("STARMETER_HUB_VIEW_TOKEN").ok().filter(|s| !s.trim().is_empty());

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "starmeter-hub {} — self-hosted multi-machine aggregation server\n\n\
                     Options:\n  \
                       --listen <HOST:PORT>       Listen address (default: 0.0.0.0:9870, env: STARMETER_HUB_LISTEN)\n  \
                       --data <DIR>               SQLite data directory (default: ./starmeter-hub-data, env: STARMETER_HUB_DATA)\n  \
                       --agent-token <TOKEN>      Token agents use to report (env: STARMETER_HUB_AGENT_TOKEN)\n  \
                       --view-token <TOKEN>       Optional read-only token for dashboard & API (env: STARMETER_HUB_VIEW_TOKEN)\n  \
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
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if agent_token.trim().is_empty() {
        agent_token = runtime::random_hex(16);
        eprintln!("starmeter-hub: generated agent token (set STARMETER_HUB_AGENT_TOKEN to persist): {agent_token}");
    }
    Ok(Some(Config { listen, data_dir, agent_token, view_token }))
}

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    auth_bearer: Option<String>,
    body: Vec<u8>,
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

fn read_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let method = parts[0].to_string();
    let (path, query) = match parts[1].split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (parts[1].to_string(), String::new()),
    };
    let mut content_len = 0usize;
    let mut auth_bearer = None;
    let mut header_count = 0usize;
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        header_count += 1;
        if header_count > 64 {
            return None;
        }
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if kl == "content-length" {
                content_len = val.parse().unwrap_or(0);
            } else if kl == "authorization"
                && let Some(tok) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer "))
            {
                auth_bearer = Some(tok.trim().to_string());
            }
        }
    }
    if content_len > MAX_BODY_BYTES {
        return None;
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body).is_err() {
        return None;
    }
    Some(HttpRequest { method, path, query, auth_bearer, body })
}

fn write_response(stream: &mut TcpStream, status: u16, reason: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_json(stream: &mut TcpStream, status: u16, reason: &str, value: &Json) {
    let text = value.serialized();
    write_response(stream, status, reason, "application/json; charset=utf-8", text.as_bytes());
}

fn has_agent_auth(state: &ServerState, req: &HttpRequest) -> bool {
    req.auth_bearer.as_deref().is_some_and(|tok| constant_time_eq(tok, &state.agent_token))
}

fn has_view_auth(state: &ServerState, req: &HttpRequest) -> bool {
    let Some(expected) = state.view_token.as_deref() else { return true };
    if has_agent_auth(state, req) {
        return true;
    }
    let given = req.auth_bearer.as_deref().or_else(|| query_param(&req.query, "token"));
    given.is_some_and(|tok| constant_time_eq(tok, expected))
}

fn handle(state: &ServerState, mut stream: TcpStream) {
    let Some(req) = read_request(&mut stream) else { return };
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_response(&mut stream, 200, "OK", "text/html; charset=utf-8", WEB_HTML.as_bytes());
        }
        ("GET", "/healthz") => {
            write_json(
                &mut stream,
                200,
                "OK",
                &Json::Object(object! { "ok" => true, "version" => starmeter_core::VERSION }),
            );
        }
        ("POST", "/api/v1/heartbeat") => {
            if !has_agent_auth(state, &req) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let Ok(Json::Object(obj)) = Json::parse(&req.body) else {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid json" }));
                return;
            };
            let device_id = obj.get("device").and_then(Json::as_str).unwrap_or("").trim().to_string();
            if device_id.is_empty() || device_id.len() > 64 {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "missing device id" }));
                return;
            }
            let input = HeartbeatInput {
                device_id: device_id.clone(),
                name: obj.get("name").and_then(Json::as_str).unwrap_or(&device_id).chars().take(64).collect(),
                os: obj.get("os").and_then(Json::as_str).unwrap_or("").chars().take(32).collect(),
                arch: obj.get("arch").and_then(Json::as_str).unwrap_or("").chars().take(32).collect(),
                version: obj.get("version").and_then(Json::as_str).unwrap_or("").chars().take(32).collect(),
                running_sessions: obj.get("runningSessions").and_then(Json::integer).unwrap_or(0),
                output_rate: obj.get("outputRate").and_then(Json::number).unwrap_or(0.0),
                active_tools: obj
                    .get("activeTools")
                    .and_then(Json::as_array)
                    .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).take(16).collect())
                    .unwrap_or_default(),
            };
            match state.store.upsert_heartbeat(&input, now()) {
                Ok(()) => write_json(&mut stream, 200, "OK", &Json::Object(object! { "ok" => true })),
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("POST", "/api/v1/usage") => {
            if !has_agent_auth(state, &req) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let Ok(Json::Object(obj)) = Json::parse(&req.body) else {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "invalid json" }));
                return;
            };
            // Accept either wrapped `{ payload, os, arch, balances, subscriptions }` or raw `devices.rs` payload.
            let payload = obj.get("payload").and_then(Json::as_object).cloned().unwrap_or_else(|| obj.clone());
            let device_id = payload
                .get("device")
                .or_else(|| obj.get("device"))
                .and_then(Json::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if device_id.is_empty() || payload.get("ranges").and_then(Json::as_object).is_none() {
                write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &Json::Object(object! { "error" => "invalid usage payload" }),
                );
                return;
            }
            let name = payload
                .get("name")
                .or_else(|| obj.get("name"))
                .and_then(Json::as_str)
                .unwrap_or(&device_id)
                .chars()
                .take(64)
                .collect();
            let input = UsageInput {
                device_id,
                name,
                os: obj.get("os").and_then(Json::as_str).unwrap_or("").chars().take(32).collect(),
                arch: obj.get("arch").and_then(Json::as_str).unwrap_or("").chars().take(32).collect(),
                version: payload
                    .get("version")
                    .or_else(|| obj.get("version"))
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(32)
                    .collect(),
                usage_payload: payload,
                balances: obj.get("balances").and_then(Json::as_array).cloned(),
                subscriptions: obj.get("subscriptions").and_then(Json::as_array).cloned(),
            };
            match state.store.upsert_usage(&input, now()) {
                Ok(()) => write_json(&mut stream, 200, "OK", &Json::Object(object! { "ok" => true })),
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", "/api/v1/devices") => {
            if !(has_agent_auth(state, &req) || has_view_auth(state, &req)) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let exclude = query_param(&req.query, "exclude");
            match state.store.device_payloads(exclude) {
                Ok(devices) => {
                    write_json(&mut stream, 200, "OK", &Json::Object(object! { "devices" => Json::Array(devices) }))
                }
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("DELETE", path) if path.starts_with("/api/v1/devices/") => {
            if !has_agent_auth(state, &req) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let id = path.trim_start_matches("/api/v1/devices/").trim();
            if id.is_empty() {
                write_json(&mut stream, 400, "Bad Request", &Json::Object(object! { "error" => "missing id" }));
                return;
            }
            match state.store.delete_device(id) {
                Ok(deleted) => write_json(&mut stream, 200, "OK", &Json::Object(object! { "deleted" => deleted })),
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", "/api/v1/overview") => {
            if !has_view_auth(state, &req) {
                write_json(&mut stream, 401, "Unauthorized", &Json::Object(object! { "error" => "unauthorized" }));
                return;
            }
            let range = query_param(&req.query, "range").unwrap_or("today");
            let device = query_param(&req.query, "device");
            match state.store.overview(range, device, now()) {
                Ok(ov) => write_json(&mut stream, 200, "OK", &Json::Object(ov)),
                Err(err) => {
                    write_json(&mut stream, 500, "Internal Server Error", &Json::Object(object! { "error" => err }))
                }
            }
        }
        ("GET", "/api/v1/widget") => {
            if !has_view_auth(state, &req) {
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
        _ => write_json(&mut stream, 404, "Not Found", &Json::Object(object! { "error" => "not found" })),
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
    let state = Arc::new(ServerState { store, agent_token: cfg.agent_token, view_token: cfg.view_token });
    for incoming in listener.incoming().flatten() {
        let state = state.clone();
        std::thread::spawn(move || handle(&state, incoming));
    }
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
            agent_token: "secret-agent-tok".into(),
            view_token: Some("secret-view-tok".into()),
        });
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let state_bg = state.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_bg.load(std::sync::atomic::Ordering::Relaxed) {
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
                    direct: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let get = |path: &str, token: Option<&str>| {
            let mut headers = Vec::new();
            if let Some(t) = token {
                headers.push(("Authorization", format!("Bearer {t}")));
            }
            http::send(&format!("{base}{path}"), Request { method: "GET", headers, direct: true, ..Default::default() })
                .unwrap()
        };

        // 1) Unauthorized rejected with 401.
        assert_eq!(post("/api/v1/heartbeat", "wrong", Json::Object(object! { "device" => "d1" })).status, 401);
        assert_eq!(get("/api/v1/overview?range=today", None).status, 401);

        // 2) Two machines report heartbeats + usage (Mac desktop + headless Linux server).
        let ts = now();
        assert_eq!(
            post(
                "/api/v1/heartbeat",
                "secret-agent-tok",
                Json::Object(object! {
                    "device" => "mac-1", "name" => "MacBook Pro", "os" => "macos", "arch" => "aarch64",
                    "runningSessions" => 1, "outputRate" => 45.0, "activeTools" => Json::Array(vec!["Claude".into()]),
                }),
            )
            .status,
            200
        );
        assert_eq!(
            post(
                "/api/v1/usage",
                "secret-agent-tok",
                Json::Object(object! {
                    "os" => "macos", "arch" => "aarch64",
                    "payload" => object! {
                        "schema" => 1, "device" => "mac-1", "name" => "MacBook Pro", "updatedAt" => ts,
                        "ranges" => object! {
                            "today" => object! {
                                "start" => ts - 600.0, "end" => ts,
                                "sources" => object! {
                                    "claude" => object! {
                                        "summary" => object! { "totalTokens" => 1000, "requests" => 3, "estimatedCostUsd" => 0.4 },
                                        "models" => Json::Array(vec![object! { "model" => "claude-opus-4-5", "totalTokens" => 1000, "requests" => 3, "estimatedCostUsd" => 0.4 }.into()]),
                                    },
                                },
                            },
                        },
                    },
                    "balances" => Json::Array(vec![object! { "id" => "deepseek-api", "label" => "DeepSeek API", "value" => "余额 ¥42.00" }.into()]),
                }),
            )
            .status,
            200
        );
        assert_eq!(
            post(
                "/api/v1/usage",
                "secret-agent-tok",
                Json::Object(object! {
                    "os" => "linux", "arch" => "x86_64",
                    "payload" => object! {
                        "schema" => 1, "device" => "linux-1", "name" => "GPU Server", "updatedAt" => ts,
                        "ranges" => object! {
                            "today" => object! {
                                "start" => ts - 600.0, "end" => ts,
                                "sources" => object! {
                                    "codex" => object! {
                                        "summary" => object! { "totalTokens" => 2500, "requests" => 5, "estimatedCostUsd" => 0.8 },
                                        "models" => Json::Array(vec![object! { "model" => "gpt-5.4", "totalTokens" => 2500, "requests" => 5, "estimatedCostUsd" => 0.8 }.into()]),
                                    },
                                },
                            },
                        },
                    },
                }),
            )
            .status,
            200
        );

        // 3) Overview merges both machines (3500 tokens, 8 requests, $1.20, 2 online).
        let ov_resp = get("/api/v1/overview?range=today", Some("secret-view-tok"));
        assert_eq!(ov_resp.status, 200);
        let ov = Json::parse(&ov_resp.body).unwrap();
        let sum = ov.as_object().unwrap().get("summary").unwrap().as_object().unwrap();
        assert_eq!(sum.get("tokens").and_then(Json::integer), Some(3500));
        assert_eq!(sum.get("requests").and_then(Json::integer), Some(8));
        assert_eq!(sum.get("onlineDevices").and_then(Json::integer), Some(2));

        // 4) Per-device overview filters cleanly to linux-1 alone (2500 tokens).
        let single_resp = get("/api/v1/overview?range=today&device=linux-1", Some("secret-view-tok"));
        let single = Json::parse(&single_resp.body).unwrap();
        assert_eq!(
            single
                .as_object()
                .unwrap()
                .get("summary")
                .unwrap()
                .as_object()
                .unwrap()
                .get("tokens")
                .and_then(Json::integer),
            Some(2500)
        );

        // 5) Widget API exposes redacted API balances + today summary.
        let w_resp = get("/api/v1/widget", Some("secret-view-tok"));
        assert_eq!(w_resp.status, 200);
        let w = Json::parse(&w_resp.body).unwrap();
        assert_eq!(w.as_object().unwrap().get("apiBalances").and_then(Json::as_array).map(Vec::len), Some(1));

        // 6) `/api/v1/devices?exclude=mac-1` returns linux-1 payload for desktop pull sync.
        let d_resp = get("/api/v1/devices?exclude=mac-1", Some("secret-agent-tok"));
        assert_eq!(d_resp.status, 200);
        let d_json = Json::parse(&d_resp.body).unwrap();
        assert_eq!(d_json.as_object().unwrap().get("devices").and_then(Json::as_array).map(Vec::len), Some(1));

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
