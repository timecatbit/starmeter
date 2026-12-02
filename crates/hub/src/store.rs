//! SQLite persistence and multi-machine aggregation for Starmeter Hub (`hub.sqlite3`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use starmeter_core::database::{self, Database, Mode, Value};
use starmeter_core::devices::{merge_usage, range_is_fresh};
use starmeter_core::files;
use starmeter_core::json::{Json, Object};
use starmeter_core::object;
use starmeter_core::preferences::{MODULES, USAGE};
use starmeter_core::runtime::RANGES;

/// A machine is considered online while its latest heartbeat is within 3 minutes (comfortably covering desktop 120s sync).
pub const ONLINE_TIMEOUT_SECS: f64 = 180.0;

pub struct HubStore {
    path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct HeartbeatInput {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub running_sessions: i64,
    pub output_rate: f64,
    pub active_tools: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct UsageInput {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub usage_payload: Object,
    pub balances: Option<Vec<Json>>,
    pub subscriptions: Option<Vec<Json>>,
}

impl HubStore {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        files::make_directory(data_dir, 0o700).map_err(|e| e.to_string())?;
        let path = data_dir.join("hub.sqlite3");
        let db = Database::open(&path, 5.0, Mode::ReadWrite).map_err(|e| e.to_string())?;
        db.execute(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS devices (
                 device_id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 os TEXT NOT NULL DEFAULT '',
                 arch TEXT NOT NULL DEFAULT '',
                 version TEXT NOT NULL DEFAULT '',
                 last_heartbeat REAL NOT NULL DEFAULT 0,
                 last_usage_at REAL NOT NULL DEFAULT 0,
                 running_sessions INTEGER NOT NULL DEFAULT 0,
                 output_rate REAL NOT NULL DEFAULT 0,
                 active_tools TEXT NOT NULL DEFAULT '[]',
                 usage_json TEXT NOT NULL DEFAULT '{}',
                 balances_json TEXT NOT NULL DEFAULT '[]',
                 subscriptions_json TEXT NOT NULL DEFAULT '[]'
             );",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self { path })
    }

    fn db(&self) -> Result<Database, String> {
        Database::open(&self.path, 5.0, Mode::ReadWrite).map_err(|e| e.to_string())
    }

    pub fn upsert_heartbeat(&self, input: &HeartbeatInput, now: f64) -> Result<(), String> {
        let db = self.db()?;
        let tools_json = Json::Array(input.active_tools.iter().map(|s| Json::from(s.as_str())).collect()).serialized();
        db.run(
            "INSERT INTO devices (
                 device_id, name, os, arch, version, last_heartbeat, running_sessions, output_rate, active_tools
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(device_id) DO UPDATE SET
                 name = CASE WHEN excluded.name != '' THEN excluded.name ELSE devices.name END,
                 os = CASE WHEN excluded.os != '' THEN excluded.os ELSE devices.os END,
                 arch = CASE WHEN excluded.arch != '' THEN excluded.arch ELSE devices.arch END,
                 version = CASE WHEN excluded.version != '' THEN excluded.version ELSE devices.version END,
                 last_heartbeat = excluded.last_heartbeat,
                 running_sessions = excluded.running_sessions,
                 output_rate = excluded.output_rate,
                 active_tools = excluded.active_tools",
            &[
                Value::Text(input.device_id.clone()),
                Value::Text(input.name.clone()),
                Value::Text(input.os.clone()),
                Value::Text(input.arch.clone()),
                Value::Text(input.version.clone()),
                Value::Real(now),
                Value::Integer(input.running_sessions.max(0)),
                Value::Real(input.output_rate.max(0.0)),
                Value::Text(tools_json),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn upsert_usage(&self, input: &UsageInput, now: f64) -> Result<(), String> {
        let db = self.db()?;
        let usage_str = Json::Object(input.usage_payload.clone()).serialized();
        let balances_str = input.balances.as_ref().map(|v| Json::Array(v.clone()).serialized());
        let subs_str = input.subscriptions.as_ref().map(|v| Json::Array(v.clone()).serialized());
        db.run(
            "INSERT INTO devices (
                 device_id, name, os, arch, version, last_heartbeat, last_usage_at, usage_json, balances_json, subscriptions_json
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(device_id) DO UPDATE SET
                 name = CASE WHEN excluded.name != '' THEN excluded.name ELSE devices.name END,
                 os = CASE WHEN excluded.os != '' THEN excluded.os ELSE devices.os END,
                 arch = CASE WHEN excluded.arch != '' THEN excluded.arch ELSE devices.arch END,
                 version = CASE WHEN excluded.version != '' THEN excluded.version ELSE devices.version END,
                 last_heartbeat = MAX(devices.last_heartbeat, excluded.last_heartbeat),
                 last_usage_at = excluded.last_usage_at,
                 usage_json = excluded.usage_json,
                 balances_json = CASE WHEN ?11 = 1 THEN excluded.balances_json ELSE devices.balances_json END,
                 subscriptions_json = CASE WHEN ?12 = 1 THEN excluded.subscriptions_json ELSE devices.subscriptions_json END",
            &[
                Value::Text(input.device_id.clone()),
                Value::Text(input.name.clone()),
                Value::Text(input.os.clone()),
                Value::Text(input.arch.clone()),
                Value::Text(input.version.clone()),
                Value::Real(now),
                Value::Real(now),
                Value::Text(usage_str),
                Value::Text(balances_str.clone().unwrap_or_else(|| "[]".into())),
                Value::Text(subs_str.clone().unwrap_or_else(|| "[]".into())),
                Value::Integer(if balances_str.is_some() { 1 } else { 0 }),
                Value::Integer(if subs_str.is_some() { 1 } else { 0 }),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn delete_device(&self, device_id: &str) -> Result<bool, String> {
        let db = self.db()?;
        db.run("DELETE FROM devices WHERE device_id = ?", &[Value::Text(device_id.to_string())])
            .map_err(|e| e.to_string())?;
        Ok(db.changes() > 0)
    }

    /// Returns raw `devices.rs` `schema: 1` payloads for all stored devices (excluding `exclude_id` if given),
    /// consumed by desktop Starmeter clients pulling from the Hub.
    pub fn device_payloads(&self, exclude_id: Option<&str>) -> Result<Vec<Json>, String> {
        let db = self.db()?;
        let rows = db
            .rows("SELECT device_id, usage_json FROM devices WHERE usage_json != '{}' ORDER BY last_usage_at DESC", &[])
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let id = database::text(&row[0]).unwrap_or("");
            if exclude_id.is_some_and(|ex| ex == id) {
                continue;
            }
            let Some(raw) = database::text(&row[1]) else { continue };
            if let Ok(Json::Object(obj)) = Json::parse_str(raw)
                && obj.get("schema") == Some(&Json::Int(1))
                && obj.get("ranges").and_then(Json::as_object).is_some()
            {
                out.push(Json::Object(obj));
            }
        }
        Ok(out)
    }

    /// Full multi-machine overview for the Komari-style Hub Web dashboard.
    pub fn overview(&self, range_key: &str, device_filter: Option<&str>, now: f64) -> Result<Object, String> {
        let range = if RANGES.iter().any(|(k, _)| *k == range_key) { range_key } else { "today" };
        let db = self.db()?;
        let rows = db
            .rows(
                "SELECT device_id, name, os, arch, version, last_heartbeat, last_usage_at,
                        running_sessions, output_rate, active_tools, usage_json, balances_json, subscriptions_json
                 FROM devices ORDER BY last_heartbeat DESC, name ASC",
                &[],
            )
            .map_err(|e| e.to_string())?;

        let mut devices_out = Vec::new();
        let mut merged_tools: HashMap<String, Object> = HashMap::new();
        let mut online_count = 0i64;
        let mut total_devices_in_scope = 0i64;
        let mut total_running = 0i64;
        let mut total_rate = 0.0_f64;
        let mut latest_balances: Vec<Json> = Vec::new();
        let mut latest_balances_at = 0.0_f64;
        let mut latest_subs: Vec<Json> = Vec::new();
        let mut latest_subs_at = 0.0_f64;

        let filter = device_filter.map(str::trim).filter(|s| !s.is_empty() && *s != "all");

        for row in rows {
            let device_id = database::text(&row[0]).unwrap_or("").to_string();
            let name = database::text(&row[1]).unwrap_or(&device_id).to_string();
            let os = database::text(&row[2]).unwrap_or("").to_string();
            let arch = database::text(&row[3]).unwrap_or("").to_string();
            let version = database::text(&row[4]).unwrap_or("").to_string();
            let last_heartbeat = database::double(&row[5]).unwrap_or(0.0);
            let last_usage_at = database::double(&row[6]).unwrap_or(0.0);
            let running_sessions = database::int(&row[7]).unwrap_or(0);
            let output_rate = database::double(&row[8]).unwrap_or(0.0);
            let active_tools = database::text(&row[9])
                .and_then(|s| Json::parse_str(s).ok())
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            let usage_obj = database::text(&row[10])
                .and_then(|s| Json::parse_str(s).ok())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();

            let include_in_agg = filter.is_none_or(|f| f == device_id || f.eq_ignore_ascii_case(&name));

            if include_in_agg
                && let Some(raw_b) = database::text(&row[11])
                && let Ok(Json::Array(arr)) = Json::parse_str(raw_b)
                && !arr.is_empty()
                && last_usage_at >= latest_balances_at
            {
                latest_balances = arr;
                latest_balances_at = last_usage_at;
            }
            if include_in_agg
                && let Some(raw_s) = database::text(&row[12])
                && let Ok(Json::Array(arr)) = Json::parse_str(raw_s)
                && !arr.is_empty()
                && last_usage_at >= latest_subs_at
            {
                latest_subs = arr;
                latest_subs_at = last_usage_at;
            }

            let online = last_heartbeat > 0.0 && (now - last_heartbeat) <= ONLINE_TIMEOUT_SECS;
            if include_in_agg {
                total_devices_in_scope += 1;
                if online {
                    online_count += 1;
                    total_running += running_sessions;
                    total_rate += output_rate;
                }
            }

            let written = usage_obj.get("updatedAt").and_then(Json::number).unwrap_or(last_usage_at);
            let range_obj = usage_obj.get("ranges").and_then(|r| r.get(range)).and_then(Json::as_object);
            let fresh_usage = range_obj.is_some_and(|ro| range_is_fresh(ro, range, written, now));
            let mut dev_tokens = 0.0_f64;
            let mut dev_cost = 0.0_f64;
            let mut dev_requests = 0.0_f64;
            let mut dev_tools: Vec<String> = Vec::new();

            if fresh_usage && let Some(sources) = range_obj.and_then(|r| r.get("sources")).and_then(Json::as_object) {
                for (source, usage) in sources.iter() {
                    if !USAGE.contains(&source.as_str()) {
                        continue;
                    }
                    let Some(usage_map) = usage.as_object() else { continue };
                    if let Some(summary) = usage_map.get("summary").and_then(Json::as_object) {
                        let tok = summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
                        let req = summary.get("requests").and_then(Json::number).unwrap_or(0.0);
                        let cost = summary.get("estimatedCostUsd").and_then(Json::number).unwrap_or(0.0);
                        if tok > 0.0 || req > 0.0 {
                            dev_tokens += tok;
                            dev_requests += req;
                            dev_cost += cost;
                            dev_tools.push(tool_label(source));
                        }
                    }
                    if include_in_agg {
                        let entry = merged_tools.entry(source.clone()).or_default();
                        merge_usage(entry, usage_map);
                    }
                }
            }
            dev_tools.sort();
            dev_tools.dedup();

            devices_out.push(
                object! {
                    "id" => device_id,
                    "name" => name,
                    "os" => os,
                    "arch" => arch,
                    "version" => version,
                    "online" => online,
                    "lastHeartbeat" => last_heartbeat,
                    "lastUsageAt" => last_usage_at,
                    "runningSessions" => if online { running_sessions } else { 0 },
                    "outputRate" => if online { output_rate } else { 0.0 },
                    "activeTools" => if online { Json::Array(active_tools) } else { Json::Array(vec![]) },
                    "tools" => Json::Array(dev_tools.into_iter().map(Json::from).collect()),
                    "tokens" => dev_tokens.round() as i64,
                    "requests" => dev_requests.round() as i64,
                    "costUsd" => dev_cost,
                }
                .into(),
            );
        }

        let mut sum_tokens = 0.0_f64;
        let mut sum_requests = 0.0_f64;
        let mut sum_cost = 0.0_f64;
        let mut tools_list: Vec<(f64, Object)> = Vec::new();
        let mut model_map: HashMap<String, (f64, f64, f64)> = HashMap::new();

        for (source, merged) in &merged_tools {
            let summary = merged.get("summary").and_then(Json::as_object);
            let tok = summary.and_then(|s| s.get("totalTokens")).and_then(Json::number).unwrap_or(0.0);
            let req = summary.and_then(|s| s.get("requests")).and_then(Json::number).unwrap_or(0.0);
            let cost = summary.and_then(|s| s.get("estimatedCostUsd")).and_then(Json::number).unwrap_or(0.0);
            sum_tokens += tok;
            sum_requests += req;
            sum_cost += cost;
            tools_list.push((
                cost,
                object! {
                    "id" => source.as_str(),
                    "name" => tool_label(source),
                    "tokens" => tok.round() as i64,
                    "requests" => req.round() as i64,
                    "costUsd" => cost,
                },
            ));
            if let Some(models) = merged.get("models").and_then(Json::as_array) {
                for m in models.iter().filter_map(Json::as_object) {
                    let mname = m.get("model").and_then(Json::as_str).unwrap_or("").trim();
                    if mname.is_empty() {
                        continue;
                    }
                    let mt = m.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
                    let mr = m.get("requests").and_then(Json::number).unwrap_or(0.0);
                    let mc = m.get("estimatedCostUsd").and_then(Json::number).unwrap_or(0.0);
                    let slot = model_map.entry(mname.to_string()).or_insert((0.0, 0.0, 0.0));
                    slot.0 += mt;
                    slot.1 += mr;
                    slot.2 += mc;
                }
            }
        }
        tools_list.sort_by(|a, b| {
            b.0.total_cmp(&a.0).then_with(|| {
                let bt = b.1.get("tokens").and_then(Json::integer).unwrap_or(0);
                let at = a.1.get("tokens").and_then(Json::integer).unwrap_or(0);
                bt.cmp(&at)
            })
        });
        let mut models_list: Vec<(String, f64, f64, f64)> =
            model_map.into_iter().map(|(k, (t, r, c))| (k, t, r, c)).collect();
        models_list.sort_by(|a, b| b.3.total_cmp(&a.3).then_with(|| b.1.total_cmp(&a.1)));
        models_list.truncate(16);

        let range_label = RANGES.iter().find(|(k, _)| *k == range).map_or(range, |(_, l)| *l);
        Ok(object! {
            "now" => now,
            "version" => starmeter_core::VERSION,
            "range" => range,
            "rangeLabel" => range_label,
            "deviceFilter" => filter.unwrap_or("all"),
            "summary" => object! {
                "tokens" => sum_tokens.round() as i64,
                "requests" => sum_requests.round() as i64,
                "costUsd" => sum_cost,
                "onlineDevices" => online_count,
                "totalDevices" => total_devices_in_scope,
                "runningSessions" => total_running,
                "outputRate" => total_rate,
            },
            "devices" => Json::Array(devices_out),
            "tools" => Json::Array(tools_list.into_iter().map(|(_, o)| Json::Object(o)).collect()),
            "models" => Json::Array(
                models_list
                    .into_iter()
                    .map(|(m, t, r, c)| {
                        object! { "model" => m, "tokens" => t.round() as i64, "requests" => r.round() as i64, "costUsd" => c }.into()
                    })
                    .collect(),
            ),
            "apiBalances" => Json::Array(latest_balances),
            "subscriptions" => Json::Array(latest_subs),
        })
    }

    /// Lightweight read-only widget JSON (for Scriptable / third-party widgets / macOS companion consumers).
    pub fn widget_snapshot(&self, now: f64) -> Result<Object, String> {
        let ov = self.overview("today", None, now)?;
        Ok(object! {
            "updatedAt" => now,
            "version" => starmeter_core::VERSION,
            "today" => ov.get("summary").cloned().unwrap_or(Json::Null),
            "apiBalances" => ov.get("apiBalances").cloned().unwrap_or_else(|| Json::Array(vec![])),
            "subscriptions" => ov.get("subscriptions").cloned().unwrap_or_else(|| Json::Array(vec![])),
            "tools" => ov.get("tools").cloned().unwrap_or_else(|| Json::Array(vec![])),
        })
    }
}

fn tool_label(key: &str) -> String {
    MODULES.iter().find(|m| m.key == key).map_or_else(|| key.to_string(), |m| m.label.clone())
}
