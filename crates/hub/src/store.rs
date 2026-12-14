//! SQLite persistence and multi-machine aggregation for Starmeter Hub (`hub.sqlite3`).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use starmeter_core::catalog;
use starmeter_core::dashboard::{self, base64_encode, brand_logo, model_title};
use starmeter_core::database::{self, Database, Mode, Value};
use starmeter_core::devices::{
    behind_entry_by_window, fresh_range_entry, merge_usage, range_is_fresh, today_window_end,
};
use starmeter_core::files;
use starmeter_core::json::{Json, Object};
use starmeter_core::object;
use starmeter_core::preferences::{MODULES, USAGE};
use starmeter_core::runtime::{RANGES, SHORT_RANGES};

/// Default fallback online timeout for legacy devices that do not send the new heartbeat protocol.
pub const ONLINE_TIMEOUT_SECS: f64 = 300.0;

pub type OnlineOverlay = HashMap<String, (bool, f64, i64, f64)>;

/// Which devices are online, in a few characters, for the statistics' tag: who is online decides which rows count
/// (a quiet one a reinstall replaced does not) and how the board shows each, and a device going quiet uploads
/// nothing, so the usage version alone would answer 304 with the old board for up to an hour (R15-11).
pub fn online_tag(overlay: &OnlineOverlay) -> String {
    online_ids_tag(overlay.iter().filter(|(_, state)| state.0).map(|(id, _)| id.as_str()).collect())
}

pub fn online_ids_tag(mut online: Vec<&str>) -> String {
    online.sort_unstable();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for id in online {
        for byte in id.bytes().chain(std::iter::once(b';')) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

pub struct HubStore {
    path: PathBuf,
    write_lock: Mutex<()>,
    /// This Hub's own secret: the account fingerprints it shows are hashed with it, so the board (public unless a
    /// password is set) never shows the plain hash of an address someone could guess and check (HUB-ACCT-7).
    salt: String,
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
    pub persist: Option<crate::live::HeartbeatPersist>,
}

/// Checks `range_is_fresh` while inheriting an IANA `tz` from payload root or `ranges.today` when absent on the
/// specific range entry (`HUB-CALENDAR-RANGES-1`).
fn range_is_fresh_in_payload(usage_obj: &Object, range_obj: &Object, range: &str, written: f64, now: f64) -> bool {
    if range_obj.contains_key("tz") || range_obj.contains_key("timezone") {
        return range_is_fresh(range_obj, range, written, now);
    }
    let inherited_tz = usage_obj
        .get("tz")
        .or_else(|| usage_obj.get("timezone"))
        .or_else(|| {
            usage_obj.get("ranges").and_then(|r| r.get("today")).and_then(|t| t.get("tz").or_else(|| t.get("timezone")))
        })
        .and_then(Json::as_str);
    if let Some(tz) = inherited_tz.filter(|s| !s.trim().is_empty()) {
        let mut with_tz = range_obj.clone();
        with_tz.insert("tz", tz);
        return range_is_fresh(&with_tz, range, written, now);
    }
    range_is_fresh(range_obj, range, written, now)
}

/// A device's record of `range` to count: its own when fresh, else, for a computer a day behind (asleep since before
/// midnight), its today as yesterday or its 7 or 30 days less their first day (UX-1). The flag says whether to count it.
fn pick_range(usage_obj: &Object, range: &str, written: f64, now: f64) -> (Option<Object>, bool) {
    let ranges = usage_obj.get("ranges").and_then(Json::as_object);
    let own = ranges.and_then(|r| r.get(range)).and_then(Json::as_object);
    // A computer's whole history doesn't go out of date: one offline for days still counts in 全部, as it did, rather
    // than leaving the total until it is back (HUB-ACCT-6). One dated ahead of the Hub still doesn't.
    if range == "all"
        && let Some(entry) = own
        && written - now <= 600.0
    {
        return (Some(entry.clone()), true);
    }
    if let Some(entry) = own.filter(|ro| range_is_fresh_in_payload(usage_obj, ro, range, written, now)) {
        return (Some(fresh_range_entry(entry, range, now - 86_400.0)), true);
    }
    match ranges.and_then(|r| behind_entry_by_window(r, range, written, now)) {
        Some(entry) => (Some(entry), true),
        None => (own.cloned(), false),
    }
}

/// Extracts compact today window, measurement timestamp, & aggregate summary from a `POST /api/v1/usage` payload
/// (`HUB-LIVE-DAY-1`, `HUB-LIVE-RESTART-1`, `HUB-LIVE-SAMPLE-1`).
pub fn extract_usage_today_window(payload: &Object) -> Option<crate::live::UsageTodayWindow> {
    let today = payload.get("ranges")?.get("today")?.as_object()?;
    let day = today.get("day").and_then(Json::as_str).map(str::trim).filter(|d| !d.is_empty()).map(String::from);
    let start = today.get("start").and_then(Json::number).filter(|s| s.is_finite() && *s > 0.0);
    let tz = today
        .get("tz")
        .or_else(|| today.get("timezone"))
        .or_else(|| payload.get("tz"))
        .or_else(|| payload.get("timezone"))
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let sample_at = today
        .get("end")
        .and_then(Json::number)
        .filter(|v| v.is_finite() && *v > 0.0)
        .or_else(|| payload.get("updatedAt").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0));
    let day_end = start.map(|s| {
        if let Some(tz_s) = tz.as_deref()
            && !today.contains_key("tz")
            && !today.contains_key("timezone")
        {
            let mut probe = today.clone();
            probe.insert("tz", tz_s);
            today_window_end(&probe, s)
        } else {
            today_window_end(today, s)
        }
    });

    let mut tokens = 0.0_f64;
    let mut output_tokens = 0.0_f64;
    let mut requests = 0.0_f64;
    let mut cost = 0.0_f64;
    let mut has_cost = false;
    if let Some(sources) = today.get("sources").and_then(Json::as_object) {
        for (source, usage) in sources.iter() {
            if !USAGE.contains(&source.as_str()) {
                continue;
            }
            let Some(summary) = usage.as_object().and_then(|u| u.get("summary")).and_then(Json::as_object) else {
                continue;
            };
            tokens += summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0).max(0.0);
            output_tokens += summary.get("outputTokens").and_then(Json::number).unwrap_or(0.0).max(0.0);
            requests += summary.get("requests").and_then(Json::number).unwrap_or(0.0).max(0.0);
            if let Some(c) = dashboard::known_cost_usd(summary) {
                cost += c;
                has_cost = true;
            }
        }
    }

    let summary = if tokens > 0.0 || requests > 0.0 {
        Some(crate::live::TodaySummary {
            day: day.clone().unwrap_or_default(),
            start,
            day_end,
            tz: tz.clone(),
            tokens: tokens.round() as i64,
            output_tokens: output_tokens.round() as i64,
            cost_usd: has_cost.then_some(cost),
            requests: requests.round() as i64,
        })
    } else {
        None
    };

    Some(crate::live::UsageTodayWindow { day, start, day_end, tz, summary, sample_at })
}

/// Atomically merges ONLY heartbeat-owned fields into `live_json`, leaving all usage-owned fields intact (`HUB-LIVE-WRITE-1`).
fn merge_heartbeat_into_live_json(existing: &str, persist: Option<&crate::live::HeartbeatPersist>) -> String {
    let mut obj = Json::parse_str(existing).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    if let Some(p) = persist {
        obj.insert("protocolNew", p.protocol_new);
        obj.insert("liveCapable", p.live_capable);
        obj.insert("lastNext", p.last_next.max(1) as i64);
        if let Some(reason) = p.live_reason.as_deref().filter(|s| !s.is_empty()) {
            obj.insert("liveReason", reason);
        } else {
            obj.remove("liveReason");
        }
        if let Some(today) = &p.today {
            obj.insert("today", today.to_json());
            if p.today_at > 0.0 {
                obj.insert("todayAt", p.today_at);
            }
            if p.today_sample_at > 0.0 {
                obj.insert("todaySampleAt", p.today_sample_at);
            }
        }
    }
    Json::Object(obj).serialized()
}

/// Atomically merges ONLY usage-owned fields into `live_json`, leaving all heartbeat-owned fields (`protocolNew`,
/// `liveCapable`, `liveReason`, `lastNext`, `today`) intact (`HUB-LIVE-WRITE-1`, `HUB-LIVE-SAMPLE-1`).
fn merge_usage_into_live_json(existing: &str, win: Option<&crate::live::UsageTodayWindow>, now: f64) -> String {
    let mut obj = Json::parse_str(existing).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    if let Some(w) = win {
        let new_sample_at = match w.sample_at.filter(|v| v.is_finite() && *v > 0.0) {
            Some(ts) if ts <= now + 600.0 => ts,
            _ => now,
        };
        let cur_day = obj.get("usageTodayDay").and_then(Json::as_str);
        let cur_start = obj.get("usageTodayStart").and_then(Json::number);
        let cur_sample_at =
            obj.get("usageSampleAt").or_else(|| obj.get("usageTodayAt")).and_then(Json::number).unwrap_or(0.0);
        let same_day = crate::live::same_local_day_window(cur_day, cur_start, w.day.as_deref(), w.start);
        if same_day && obj.contains_key("usageToday") && new_sample_at < cur_sample_at {
            return Json::Object(obj).serialized();
        }
        if let Some(day) = w.day.as_deref().filter(|s| !s.is_empty()) {
            obj.insert("usageTodayDay", day);
        } else {
            obj.remove("usageTodayDay");
        }
        if let Some(s) = w.start.filter(|v| v.is_finite() && *v > 0.0) {
            obj.insert("usageTodayStart", s);
        } else {
            obj.remove("usageTodayStart");
        }
        if let Some(e) = w.day_end.filter(|v| v.is_finite() && *v > 0.0) {
            obj.insert("usageTodayEnd", e);
        } else {
            obj.remove("usageTodayEnd");
        }
        if let Some(tz) = w.tz.as_deref().filter(|s| !s.is_empty()) {
            obj.insert("usageTodayTz", tz);
        }
        if let Some(summary) = &w.summary {
            obj.insert("usageToday", summary.to_json());
        } else {
            obj.remove("usageToday");
        }
        obj.insert("usageTodayAt", now);
        obj.insert("usageSampleAt", new_sample_at);
    }
    Json::Object(obj).serialized()
}

/// This Hub's secret for the account fingerprints it shows (HUB-ACCT-7), made once and kept: a new one changes every
/// account's id on the board. A file that can't be read is not written over, the Hub doesn't start; one cut short or
/// emptied by hand is replaced; two first starts at once keep one between them (R15-27).
fn account_salt(data_dir: &Path) -> Result<String, String> {
    let path = data_dir.join("account-salt");
    let usable = |text: String| Some(text.trim().to_string()).filter(|salt| salt.len() >= 32);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            if let Some(salt) = usable(text) {
                return Ok(salt);
            }
            let fresh = starmeter_core::runtime::random_hex(32);
            files::replace_atomically(&path, fresh.as_bytes(), ".salt-", || Ok(())).map_err(|e| e.to_string())?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Written aside, then linked in only where no other start of the Hub has put one first.
            let aside = data_dir.join(format!(".salt-{}", starmeter_core::runtime::random_hex(8)));
            files::replace_atomically(&aside, starmeter_core::runtime::random_hex(32).as_bytes(), ".salt-", || Ok(()))
                .map_err(|e| e.to_string())?;
            let linked = std::fs::hard_link(&aside, &path);
            if let Err(error) = &linked
                && error.kind() != std::io::ErrorKind::AlreadyExists
                && !path.exists()
            {
                // A file system without links: moved in instead.
                std::fs::rename(&aside, &path).map_err(|e| format!("cannot keep {}: {e}", path.display()))?;
            }
            let _ = std::fs::remove_file(&aside);
        }
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    }
    std::fs::read_to_string(&path).ok().and_then(usable).ok_or_else(|| format!("cannot keep {}", path.display()))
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
                 subscriptions_json TEXT NOT NULL DEFAULT '[]',
                 live_json TEXT NOT NULL DEFAULT '{}',
                 first_seen REAL NOT NULL DEFAULT 0
             );",
        )
        .map_err(|e| e.to_string())?;
        let cols = db.rows("PRAGMA table_info(devices)", &[]).map_err(|e| e.to_string())?;
        let has_live_json = cols.iter().any(|r| database::text(&r[1]) == Some("live_json"));
        if !has_live_json {
            db.execute("ALTER TABLE devices ADD COLUMN live_json TEXT NOT NULL DEFAULT '{}';")
                .map_err(|e| e.to_string())?;
        }
        // When the Hub first heard from a device, to tell a reinstall (the old one stopped before the new one began)
        // from two computers of one name reporting side by side (R15-12).
        if !cols.iter().any(|r| database::text(&r[1]) == Some("first_seen")) {
            db.execute("ALTER TABLE devices ADD COLUMN first_seen REAL NOT NULL DEFAULT 0;")
                .map_err(|e| e.to_string())?;
        }
        // A row from before it was first heard from by the earliest time it keeps: the last of its usage and of its
        // heartbeats, whichever came first. Taking the time of its next report instead lost what showed two computers
        // of one name side by side, a busy one's usage kept from before the other went quiet (R17-10). It is never
        // earlier than when the row was truly first heard from, so a reinstall that time would tell is still told. A
        // Hub that already has the column fills the rows that haven't reported since.
        db.execute(
            "UPDATE devices SET first_seen = CASE
                 WHEN last_heartbeat > 0 AND last_usage_at > 0 THEN MIN(last_heartbeat, last_usage_at)
                 ELSE MAX(last_heartbeat, last_usage_at)
             END
             WHERE first_seen <= 0 AND (last_heartbeat > 0 OR last_usage_at > 0);",
        )
        .map_err(|e| e.to_string())?;
        let salt = account_salt(data_dir)?;
        Ok(Self { path, write_lock: Mutex::new(()), salt })
    }

    /// An account's fingerprint as this Hub shows it: the same account the same everywhere on this Hub, but not the
    /// hash its computers made of the address. A device's own legacy key (its name) is shown as it is.
    fn shown_fingerprints(&self, value: &mut Json) {
        match value {
            Json::Array(items) => items.iter_mut().for_each(|item| self.shown_fingerprints(item)),
            Json::Object(map) => {
                let keys: Vec<String> = map.keys().cloned().collect();
                for key in keys {
                    let Some(item) = map.get_mut(&key) else { continue };
                    if key == "fingerprint"
                        && let Some(fp) = item.as_str().filter(|fp| !fp.starts_with("legacy:")).map(String::from)
                    {
                        let kind = fp.split_once(':').map_or("acct", |(kind, _)| kind).to_string();
                        let digest = starmeter_core::py::sha256_hex(format!("{}\0{fp}", self.salt).as_bytes());
                        *item = Json::from(format!("{kind}:{}", &digest[..12]));
                    } else {
                        self.shown_fingerprints(item);
                    }
                }
            }
            _ => {}
        }
    }

    fn db(&self) -> Result<Database, String> {
        Database::open(&self.path, 5.0, Mode::ReadWrite).map_err(|e| e.to_string())
    }

    /// Every device as the board reads it, by name: id, name, os, arch, version, last heartbeat, last usage, running
    /// sessions, output rate, active tools, usage, balances, subscriptions, first seen.
    fn device_rows(&self) -> Result<Vec<Vec<Value>>, String> {
        self.db()?
            .rows(
                "SELECT device_id, name, os, arch, version, last_heartbeat, last_usage_at,
                        running_sessions, output_rate, active_tools, usage_json, balances_json, subscriptions_json,
                        first_seen
                 FROM devices ORDER BY LOWER(name) ASC, device_id ASC",
                &[],
            )
            .map_err(|e| e.to_string())
    }

    pub fn upsert_heartbeat(&self, input: &HeartbeatInput, now: f64) -> Result<(), String> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let db = self.db()?;
        let tools_json = Json::Array(input.active_tools.iter().map(|s| Json::from(s.as_str())).collect()).serialized();
        let existing_live = db
            .rows("SELECT live_json FROM devices WHERE device_id = ?", &[Value::Text(input.device_id.clone())])
            .ok()
            .and_then(|mut rows| rows.pop())
            .and_then(|r| database::text(&r[0]).map(String::from))
            .unwrap_or_else(|| "{}".to_string());
        let live_json = merge_heartbeat_into_live_json(&existing_live, input.persist.as_ref());
        db.run(
            "INSERT INTO devices (
                 device_id, name, os, arch, version, last_heartbeat, running_sessions, output_rate, active_tools, live_json,
                 first_seen
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?6)
             ON CONFLICT(device_id) DO UPDATE SET
                 first_seen = CASE WHEN devices.first_seen > 0 THEN devices.first_seen ELSE excluded.first_seen END,
                 name = CASE WHEN excluded.name != '' THEN excluded.name ELSE devices.name END,
                 os = CASE WHEN excluded.os != '' THEN excluded.os ELSE devices.os END,
                 arch = CASE WHEN excluded.arch != '' THEN excluded.arch ELSE devices.arch END,
                 version = CASE WHEN excluded.version != '' THEN excluded.version ELSE devices.version END,
                 last_heartbeat = excluded.last_heartbeat,
                 running_sessions = excluded.running_sessions,
                 output_rate = excluded.output_rate,
                 active_tools = excluded.active_tools,
                 live_json = excluded.live_json",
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
                Value::Text(live_json),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn upsert_usage(&self, input: &UsageInput, now: f64) -> Result<(), String> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let db = self.db()?;
        let usage_str = Json::Object(input.usage_payload.clone()).serialized();
        let balances_str = input.balances.as_ref().map(|v| Json::Array(v.clone()).serialized());
        let subs_str = input.subscriptions.as_ref().map(|v| Json::Array(v.clone()).serialized());
        let today_win = extract_usage_today_window(&input.usage_payload);
        let existing_live = db
            .rows("SELECT live_json FROM devices WHERE device_id = ?", &[Value::Text(input.device_id.clone())])
            .ok()
            .and_then(|mut rows| rows.pop())
            .and_then(|r| database::text(&r[0]).map(String::from))
            .unwrap_or_else(|| "{}".to_string());
        let live_json = merge_usage_into_live_json(&existing_live, today_win.as_ref(), now);
        db.run(
            "INSERT INTO devices (
                 device_id, name, os, arch, version, last_heartbeat, last_usage_at, usage_json, balances_json, subscriptions_json, live_json,
                 first_seen
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?6)
             ON CONFLICT(device_id) DO UPDATE SET
                 first_seen = CASE WHEN devices.first_seen > 0 THEN devices.first_seen ELSE excluded.first_seen END,
                 name = CASE WHEN excluded.name != '' THEN excluded.name ELSE devices.name END,
                 os = CASE WHEN excluded.os != '' THEN excluded.os ELSE devices.os END,
                 arch = CASE WHEN excluded.arch != '' THEN excluded.arch ELSE devices.arch END,
                 version = CASE WHEN excluded.version != '' THEN excluded.version ELSE devices.version END,
                 last_heartbeat = MAX(devices.last_heartbeat, excluded.last_heartbeat),
                 last_usage_at = excluded.last_usage_at,
                 usage_json = excluded.usage_json,
                 balances_json = CASE WHEN ?12 = 1 THEN excluded.balances_json ELSE devices.balances_json END,
                 subscriptions_json = CASE WHEN ?13 = 1 THEN excluded.subscriptions_json ELSE devices.subscriptions_json END,
                 live_json = excluded.live_json",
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
                Value::Text(live_json),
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

    /// Loads compact persisted device metadata on Hub startup to seed the in-memory `LiveState` without loading
    /// bulk `usage_json` history into memory (`HUB-LIVE-RESTART-1`).
    pub fn seed_devices(&self) -> Result<Vec<crate::live::DeviceSeed>, String> {
        let db = self.db()?;
        let rows = db
            .rows(
                "SELECT device_id, name, os, arch, version, last_heartbeat, last_usage_at,
                        running_sessions, output_rate, active_tools, live_json
                 FROM devices ORDER BY LOWER(name) ASC, device_id ASC",
                &[],
            )
            .map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let device_id = database::text(&row[0]).unwrap_or("").to_string();
            if device_id.is_empty() {
                continue;
            }
            let last_heartbeat = database::double(&row[5]).unwrap_or(0.0);
            let last_usage_at = database::double(&row[6]).unwrap_or(0.0);
            let active_tools = database::text(&row[9])
                .and_then(|s| Json::parse_str(s).ok())
                .and_then(|v| v.as_array().cloned())
                .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                .unwrap_or_default();
            let raw_live = database::text(&row[10]).unwrap_or("{}");
            // One-time lazy backfill for databases upgraded from before `live_json`: read one row's `usage_json`
            // at a time so startup RAM never holds all devices' full history simultaneously.
            let live_obj = if raw_live == "{}" && last_usage_at > 0.0 {
                let migrated = db
                    .rows("SELECT usage_json FROM devices WHERE device_id = ?", &[Value::Text(device_id.clone())])
                    .ok()
                    .and_then(|mut rs| rs.pop())
                    .and_then(|r| database::text(&r[0]).and_then(|s| Json::parse_str(s).ok()))
                    .and_then(|v| v.as_object().and_then(extract_usage_today_window));
                let json_str = merge_usage_into_live_json("{}", migrated.as_ref(), last_usage_at);
                let _ = db.run(
                    "UPDATE devices SET live_json = ? WHERE device_id = ?",
                    &[Value::Text(json_str.clone()), Value::Text(device_id.clone())],
                );
                Json::parse_str(&json_str).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
            } else {
                Json::parse_str(raw_live).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
            };

            let protocol_new = live_obj.get("protocolNew").and_then(Json::as_bool).unwrap_or(false);
            let live_capable = live_obj.get("liveCapable").and_then(Json::as_bool).unwrap_or(false);
            let live_reason =
                live_obj.get("liveReason").and_then(Json::as_str).filter(|s| !s.is_empty()).map(String::from);
            let last_next = live_obj.get("lastNext").and_then(Json::integer).filter(|&n| n > 0).map(|n| n as u64);
            let today = live_obj.get("today").and_then(Json::as_object).and_then(crate::live::TodaySummary::from_json);
            let today_at =
                live_obj.get("todayAt").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
            let today_sample_at = live_obj
                .get("todaySampleAt")
                .and_then(Json::number)
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(today_at);
            let usage_today_day =
                live_obj.get("usageTodayDay").and_then(Json::as_str).filter(|s| !s.is_empty()).map(String::from);
            let usage_today_start =
                live_obj.get("usageTodayStart").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0);
            let usage_today_end =
                live_obj.get("usageTodayEnd").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0);
            let usage_today_tz =
                live_obj.get("usageTodayTz").and_then(Json::as_str).filter(|s| !s.is_empty()).map(String::from);
            let usage_today =
                live_obj.get("usageToday").and_then(Json::as_object).and_then(crate::live::TodaySummary::from_json);
            let usage_today_at = live_obj
                .get("usageTodayAt")
                .and_then(Json::number)
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(last_usage_at);
            let usage_sample_at = live_obj
                .get("usageSampleAt")
                .and_then(Json::number)
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(usage_today_at);

            out.push(crate::live::DeviceSeed {
                name: database::text(&row[1]).unwrap_or(&device_id).to_string(),
                device_id,
                os: database::text(&row[2]).unwrap_or("").to_string(),
                arch: database::text(&row[3]).unwrap_or("").to_string(),
                version: database::text(&row[4]).unwrap_or("").to_string(),
                last_heartbeat,
                last_usage_at,
                running_sessions: database::int(&row[7]).unwrap_or(0),
                output_rate: database::double(&row[8]).unwrap_or(0.0),
                active_tools,
                protocol_new,
                live_capable,
                live_reason,
                last_next,
                today,
                today_at,
                today_sample_at,
                usage_today_day,
                usage_today_start,
                usage_today_end,
                usage_today_tz,
                usage_today,
                usage_today_at,
                usage_sample_at,
            });
        }
        Ok(out)
    }

    /// The devices as a desktop's pull reads them, in `device_rows`' order and places, without the balances and
    /// subscriptions it doesn't take, and at index 14 whether each has uploaded at all. `with_usage` reads the uploads
    /// too (index 10); without, the rows are only what the pull's tag needs, read on every poll: one upload can be
    /// megabytes of history (R17-11).
    fn pull_rows(&self, db: &Database, with_usage: bool) -> Result<Vec<Vec<Value>>, String> {
        let usage = if with_usage { "usage_json" } else { "NULL" };
        db.rows(
            &format!(
                "SELECT device_id, name, os, arch, version, last_heartbeat, last_usage_at,
                        running_sessions, output_rate, active_tools, {usage}, NULL, NULL, first_seen,
                        usage_json != '{{}}'
                 FROM devices ORDER BY LOWER(name) ASC, device_id ASC"
            ),
            &[],
        )
        .map_err(|e| e.to_string())
    }

    /// Which of `rows` (`pull_rows`) a desktop pulls: each one that uploaded, but the caller (`exclude_id`) and any a
    /// reinstall replaced, whose history is the newer one's again: a reinstalled computer pulling its own old row
    /// would count its history twice (R15-06).
    fn pulled<'a>(
        rows: &'a [Vec<Value>],
        exclude_id: Option<&str>,
        replaced: &HashMap<String, String>,
    ) -> impl Iterator<Item = &'a Vec<Value>> {
        rows.iter().filter(move |row| {
            let id = database::text(&row[0]).unwrap_or("");
            database::int(&row[14]) == Some(1) && exclude_id.is_none_or(|ex| ex != id) && !replaced.contains_key(id)
        })
    }

    /// The tag of the pulled rows: each one's id and when it last uploaded.
    fn pull_tag<'a>(rows: impl Iterator<Item = &'a Vec<Value>>) -> String {
        let mut ids: Vec<(&str, f64)> =
            rows.map(|row| (database::text(&row[0]).unwrap_or(""), database::double(&row[6]).unwrap_or(0.0))).collect();
        ids.sort_by(|a, b| a.0.cmp(b.0));
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for (id, at) in ids {
            for byte in format!("{id}={at};").bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        format!("\"d-{hash:016x}\"")
    }

    /// Raw `devices.rs` `schema: 1` payloads for the devices a desktop pulls (`pulled`), newest first, with their tag,
    /// from one reading: the tag sent with them is theirs, not one read a moment before while another computer
    /// uploaded (R17-11).
    pub fn device_payloads_tagged(
        &self,
        exclude_id: Option<&str>,
        now: f64,
        overlay: Option<&OnlineOverlay>,
    ) -> Result<(String, Vec<Json>), String> {
        let rows = self.pull_rows(&self.db()?, true)?;
        let replaced = replaced_devices(&rows, now, overlay);
        let tag = Self::pull_tag(Self::pulled(&rows, exclude_id, &replaced));
        let mut pulled: Vec<&Vec<Value>> = Self::pulled(&rows, exclude_id, &replaced).collect();
        pulled
            .sort_by(|a, b| database::double(&b[6]).unwrap_or(0.0).total_cmp(&database::double(&a[6]).unwrap_or(0.0)));
        let mut out = Vec::new();
        for row in pulled {
            let Some(raw) = database::text(&row[10]) else { continue };
            if let Ok(Json::Object(obj)) = Json::parse_str(raw)
                && obj.get("schema") == Some(&Json::Int(1))
                && obj.get("ranges").and_then(Json::as_object).is_some()
            {
                out.push(Json::Object(obj));
            }
        }
        Ok((tag, out))
    }

    /// A tag of the other computers' payloads, changing when any of them uploads, joins, is removed or is found
    /// replaced by a reinstall, so a desktop that already has them is answered 304 (UX-6, R15-06). Read without the
    /// uploads, but the few a reinstall check needs, as every desktop asks every minute (R17-11).
    pub fn device_payloads_tag(
        &self,
        exclude_id: Option<&str>,
        now: f64,
        overlay: Option<&OnlineOverlay>,
    ) -> Result<String, String> {
        let db = self.db()?;
        let rows = self.pull_rows(&db, false)?;
        let replaced = replaced_among(&rows, now, overlay, |row: &[Value]| {
            let id = database::text(&row[0])?;
            let found = db.first("SELECT usage_json FROM devices WHERE device_id = ?", &[Value::Text(id.into())]);
            match found.ok()??.into_iter().next()? {
                Value::Text(usage) => Some(Cow::Owned(usage)),
                _ => None,
            }
        });
        Ok(Self::pull_tag(Self::pulled(&rows, exclude_id, &replaced)))
    }

    /// Full multi-machine overview for scripting / overview API consumers.
    pub fn overview(
        &self,
        range_key: &str,
        device_filter: Option<&str>,
        now: f64,
        overlay: Option<&OnlineOverlay>,
    ) -> Result<Object, String> {
        let range = if RANGES.iter().any(|(k, _)| *k == range_key) { range_key } else { "today" };
        let rows = self.device_rows()?;

        let mut devices_out = Vec::new();
        let mut merged_tools: HashMap<String, Object> = HashMap::new();
        let mut online_count = 0i64;
        let mut total_devices_in_scope = 0i64;
        let mut total_running = 0i64;
        let mut total_rate = 0.0_f64;
        let mut merged_balances: HashMap<String, ApiServiceMerge> = HashMap::new();
        let mut merged_subs: HashMap<String, SubServiceMerge> = HashMap::new();

        let filter = device_filter.map(str::trim).filter(|s| !s.is_empty() && *s != "all");
        let filter_matches_id = filter.is_some_and(|f| rows.iter().any(|r| database::text(&r[0]) == Some(f)));
        let replaced = replaced_devices(&rows, now, overlay);
        // Two devices of one name are told apart by a short id, as the snapshot does (HUB-ACCT-8).
        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for row in &rows {
            *name_counts.entry(name_key(database::text(&row[1]).unwrap_or(""))).or_default() += 1;
        }
        let shown_names: HashMap<String, String> = rows
            .iter()
            .filter_map(|r| {
                let id = database::text(&r[0])?.to_string();
                let n = database::text(&r[1]).unwrap_or(&id).to_string();
                let shown = if name_counts.get(&name_key(&n)).copied().unwrap_or(0) > 1 {
                    format!("{n} ({})", id.chars().take(6).collect::<String>())
                } else {
                    n
                };
                Some((id, shown))
            })
            .collect();
        let shown_name = |id: &str| shown_names.get(id).cloned().unwrap_or_default();

        for row in rows {
            let device_id = database::text(&row[0]).unwrap_or("").to_string();
            let raw_name = database::text(&row[1]).unwrap_or(&device_id).to_string();
            let name = if name_counts.get(&name_key(&raw_name)).copied().unwrap_or(0) > 1 {
                format!("{raw_name} ({})", device_id.chars().take(6).collect::<String>())
            } else {
                raw_name.clone()
            };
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

            // A device a reinstall replaced counts only when asked for by its id: by name it is the newer one's
            // history again (R15-12).
            let replaced_by = replaced.get(&device_id).map(|newer| shown_name(newer));
            let include_in_agg = match filter {
                None => replaced_by.is_none(),
                Some(f) if filter_matches_id => f == device_id,
                Some(f) => name_key(f) == name_key(&raw_name) && replaced_by.is_none(),
            };

            if include_in_agg
                && let Some(raw_b) = database::text(&row[11])
                && let Ok(Json::Array(arr)) = Json::parse_str(raw_b)
            {
                merge_api_items(&mut merged_balances, &arr, last_usage_at, &name);
            }
            if include_in_agg
                && let Some(raw_s) = database::text(&row[12])
                && let Ok(Json::Array(arr)) = Json::parse_str(raw_s)
            {
                merge_sub_items(&mut merged_subs, &arr, last_usage_at, &device_id, &name);
            }

            let (online, last_heartbeat, running_sessions, output_rate) =
                if let Some(&(on, seen, run, rate)) = overlay.and_then(|m| m.get(&device_id)) {
                    (on, last_heartbeat.max(seen), run, rate)
                } else {
                    (
                        last_heartbeat > 0.0 && (now - last_heartbeat) <= ONLINE_TIMEOUT_SECS,
                        last_heartbeat,
                        running_sessions,
                        output_rate,
                    )
                };
            if include_in_agg {
                total_devices_in_scope += 1;
                if online {
                    online_count += 1;
                    total_running += running_sessions;
                    total_rate += output_rate;
                }
            }

            // Use Hub's own receipt timestamp (`last_usage_at`) for freshness so devices with fast local clocks
            // are never silently dropped (`HUB-13`).
            let (picked, fresh_usage) = pick_range(&usage_obj, range, last_usage_at, now);
            let range_obj = picked.as_ref();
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
                        let cost = dashboard::known_cost_usd(summary).unwrap_or(0.0);
                        if tok > 0.0 || req > 0.0 {
                            dev_tokens += tok;
                            dev_requests += req;
                            dev_cost += cost;
                            dev_tools.push(tool_label(source));
                        }
                    }
                    if include_in_agg {
                        let normalized = normalize_usage_fields(usage_map);
                        let entry = merged_tools.entry(source.clone()).or_default();
                        merge_usage(entry, &normalized);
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
                    "fresh" => (online || fresh_usage) && (replaced_by.is_none() || (include_in_agg && filter.is_some())),
                    "replacedBy" => replaced_by.map_or(Json::Null, Json::from),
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
            let cost = summary.and_then(dashboard::known_cost_usd).unwrap_or(0.0);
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
                    let mc = dashboard::known_cost_usd(m).unwrap_or(0.0);
                    // One name per model, as the panel's: no date stamp or provider path (UX-8).
                    let slot =
                        model_map.entry(dashboard::model_key(Some(&Json::from(mname)))).or_insert((0.0, 0.0, 0.0));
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
            "apiBalances" => {
                let mut list = Json::Array(
                    finalize_api_services(merged_balances).into_iter().map(|(_, (_, obj, _))| Json::Object(obj)).collect(),
                );
                self.shown_fingerprints(&mut list);
                list
            },
            "subscriptions" => {
                let mut list = Json::Array(
                    finalize_sub_services(merged_subs, false)
                        .into_iter()
                        .map(|(_, (_, obj, _))| Json::Object(obj))
                        .collect(),
                );
                self.shown_fingerprints(&mut list);
                list
            },
        })
    }

    /// Lightweight read-only widget JSON (for Scriptable / third-party widgets / macOS companion consumers).
    pub fn widget_snapshot(&self, now: f64) -> Result<Object, String> {
        let ov = self.overview("today", None, now, None)?;
        Ok(object! {
            "updatedAt" => now,
            "version" => starmeter_core::VERSION,
            "today" => ov.get("summary").cloned().unwrap_or(Json::Null),
            "apiBalances" => ov.get("apiBalances").cloned().unwrap_or_else(|| Json::Array(vec![])),
            "subscriptions" => ov.get("subscriptions").cloned().unwrap_or_else(|| Json::Array(vec![])),
            "tools" => ov.get("tools").cloned().unwrap_or_else(|| Json::Array(vec![])),
        })
    }

    /// Full statistics for the selected Hub route.
    pub fn snapshot(
        &self,
        range_key: &str,
        group_key: &str,
        device_filter: Option<&str>,
        now: f64,
        overlay: Option<&OnlineOverlay>,
        logo_bytes: impl Fn(&str) -> Option<&'static [u8]>,
    ) -> Result<Object, String> {
        let range = if RANGES.iter().any(|(k, _)| *k == range_key) { range_key } else { "today" };
        let grouping = if group_key == "model" { "model" } else { "tool" };
        let filter = device_filter.map(str::trim).filter(|s| !s.is_empty() && *s != "all");
        let rows = self.device_rows()?;

        let mut merged_tools: HashMap<String, Object> = HashMap::new();
        let mut device_list: Vec<Json> = Vec::new();
        let mut online_count = 0i64;
        let mut total_in_scope = 0i64;
        let mut online_all = 0i64;
        let mut total_all = 0i64;
        let mut total_running = 0i64;
        let mut total_rate = 0.0_f64;
        let mut merged_balances: HashMap<String, ApiServiceMerge> = HashMap::new();
        let mut merged_subs: HashMap<String, SubServiceMerge> = HashMap::new();
        let mut focused_name: Option<String> = None;
        let mut focused_updated: Option<f64> = None;
        let mut latest_day: Option<String> = None;

        // Disambiguate duplicate device names: prefer exact `device_id` match before falling back to name (`HUB-21`).
        let filter_matches_id = filter.is_some_and(|f| rows.iter().any(|r| database::text(&r[0]) == Some(f)));
        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for row in &rows {
            let n = name_key(database::text(&row[1]).unwrap_or(""));
            *name_counts.entry(n).or_default() += 1;
        }
        let replaced = replaced_devices(&rows, now, overlay);
        let shown_names: HashMap<String, String> = rows
            .iter()
            .filter_map(|r| {
                let id = database::text(&r[0])?.to_string();
                let n = database::text(&r[1]).unwrap_or(&id).to_string();
                let shown = if name_counts.get(&name_key(&n)).copied().unwrap_or(0) > 1 {
                    format!("{n} ({})", id.chars().take(6).collect::<String>())
                } else {
                    n
                };
                Some((id, shown))
            })
            .collect();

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
            let usage_obj = database::text(&row[10])
                .and_then(|s| Json::parse_str(s).ok())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();

            // A device a reinstall replaced counts only when looked at on its own (HUB-ACCT-2).
            let replaced_by = replaced.get(&device_id).map(|newer| shown_names.get(newer).cloned().unwrap_or_default());
            let include = match filter {
                None => replaced_by.is_none(),
                Some(f) if filter_matches_id => f == device_id,
                Some(f) => name_key(f) == name_key(&name) && replaced_by.is_none(),
            };
            let (online, last_heartbeat, running_sessions, output_rate) =
                if let Some(&(on, seen, run, rate)) = overlay.and_then(|m| m.get(&device_id)) {
                    (on, last_heartbeat.max(seen), run, rate)
                } else {
                    (
                        last_heartbeat > 0.0 && (now - last_heartbeat) <= ONLINE_TIMEOUT_SECS,
                        last_heartbeat,
                        running_sessions,
                        output_rate,
                    )
                };
            total_all += 1;
            if online {
                online_all += 1;
            }
            // Use Hub's own receipt timestamp (`last_usage_at`) so fast client clocks are never dropped (`HUB-13`).
            let (picked, fresh_usage) = pick_range(&usage_obj, range, last_usage_at, now);
            let range_obj = picked.as_ref();
            let dup_name = name_counts.get(&name_key(&name)).copied().unwrap_or(0) > 1;
            let display_name = if dup_name {
                let short_id: String = device_id.chars().take(6).collect();
                format!("{name} ({short_id})")
            } else {
                name.clone()
            };

            if include {
                total_in_scope += 1;
                if filter.is_some() && focused_name.is_none() {
                    focused_name = Some(display_name.clone());
                    focused_updated = Some(last_usage_at.max(last_heartbeat));
                }
                if online {
                    online_count += 1;
                    total_running += running_sessions;
                    total_rate += output_rate;
                }
                if let Some(d) = range_obj.and_then(|ro| ro.get("day")).and_then(Json::as_str)
                    && latest_day.as_deref().is_none_or(|cur| d > cur)
                {
                    latest_day = Some(d.to_string());
                }
                if let Some(raw_b) = database::text(&row[11])
                    && let Ok(Json::Array(arr)) = Json::parse_str(raw_b)
                {
                    merge_api_items(&mut merged_balances, &arr, last_usage_at, &display_name);
                }
                if let Some(raw_s) = database::text(&row[12])
                    && let Ok(Json::Array(arr)) = Json::parse_str(raw_s)
                {
                    merge_sub_items(&mut merged_subs, &arr, last_usage_at, &device_id, &display_name);
                }
            }

            let mut dev_tokens = 0.0_f64;
            let mut dev_cost = 0.0_f64;
            let mut has_cost = false;
            let mut dev_requests = 0.0;
            // The tools this device used most in the range, by tokens, for its row on the overview.
            let mut dev_tools: Vec<(f64, String)> = Vec::new();
            if fresh_usage && let Some(sources) = range_obj.and_then(|r| r.get("sources")).and_then(Json::as_object) {
                for (source, usage) in sources.iter() {
                    if !USAGE.contains(&source.as_str()) {
                        continue;
                    }
                    let Some(usage_map) = usage.as_object() else { continue };
                    if let Some(summary) = usage_map.get("summary").and_then(Json::as_object) {
                        dev_requests += summary.get("requests").and_then(Json::number).unwrap_or(0.0);
                        let source_tokens = summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
                        dev_tokens += source_tokens;
                        if source_tokens > 0.0 {
                            dev_tools.push((source_tokens, source.clone()));
                        }
                        if let Some(c) = dashboard::known_cost_usd(summary) {
                            dev_cost += c;
                            has_cost = true;
                        }
                    }
                    if include {
                        let normalized = normalize_usage_fields(usage_map);
                        let entry = merged_tools.entry(source.clone()).or_default();
                        merge_usage(entry, &normalized);
                    }
                }
            }

            let today_hours = device_today_hours(&usage_obj, last_usage_at, now);
            dev_tools.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            // The top four by name, and how many it used, so the row can say +N for the rest (R15-22).
            let tool_count = dev_tools.len() as i64;
            let tools: Vec<Json> = dev_tools
                .into_iter()
                .take(4)
                .map(|(t, id)| object! { "id" => id, "tokens" => t.round() as i64 }.into())
                .collect();

            device_list.push(
                object! {
                    "id" => device_id,
                    "name" => display_name,
                    "os" => os,
                    "arch" => arch,
                    "version" => version,
                    "online" => online,
                    // A reinstall's old row is left out of every total, but on its own page it shows its own figures,
                    // which that page counts (R15-05).
                    "fresh" => (online || fresh_usage) && (replaced_by.is_none() || (include && filter.is_some())),
                    "replacedBy" => replaced_by.clone().map_or(Json::Null, Json::from),
                    "updatedAt" => last_usage_at.max(last_heartbeat),
                    "lastUsage" => last_usage_at,
                    "runningSessions" => if online { running_sessions } else { 0 },
                    "outputRate" => if online { output_rate } else { 0.0 },
                    "tokens" => dev_tokens.round() as i64, "requests" => dev_requests as i64,
                    "costUsd" => if has_cost { Json::from(dev_cost) } else { Json::Null },
                    "todayHours" => Json::Array(today_hours.into_iter().map(Json::from).collect()),
                    "tools" => Json::Array(tools),
                    "toolCount" => tool_count,
                }
                .into(),
            );
        }

        let hourly = SHORT_RANGES.contains(&range);
        let BuiltSeries { dates, times, positions, partial, unit, span, histories } =
            build_series(&merged_tools, range, hourly, now);

        let mut providers: Vec<Json> = Vec::new();
        // Stable tie-break for equal cost, Token and Credits across refreshes.
        let mut model_acc = BTreeMap::<String, ModelCardAcc>::new();

        for source in USAGE {
            let Some(merged) = merged_tools.get(source) else { continue };
            let Some(summary) = merged.get("summary").and_then(Json::as_object) else { continue };
            let tokens = summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
            let requests = summary.get("requests").and_then(Json::number).unwrap_or(0.0).round() as i64;
            if tokens <= 0.0 && requests <= 0 {
                continue;
            }
            let output = summary.get("outputTokens").and_then(Json::number).unwrap_or(0.0);
            let (cache, cache_inputs) = match cache_counts(summary) {
                Some((cached, inputs)) => (Some((cached / inputs).min(1.0)), inputs),
                None => (None, 0.0),
            };
            let unpriced = summary.get("unpricedRequests").and_then(Json::number).unwrap_or(0.0).round() as i64;
            let cost = dashboard::known_cost_usd(summary);
            // No Credits is no Credits, as on the panel: a tool whose upload carries 0 (Magpie, which also counts Qoder's
            // Credits when there are any) doesn't read "· 0.0 Credits".
            let credits = summary.get("credits").and_then(Json::number).filter(|credits| *credits != 0.0);
            let sessions = summary.get("sessions").and_then(Json::number).unwrap_or(0.0).round() as i64;

            // This tool's models by one name each, shown as the busiest spelling of it (UX-8).
            let mut named = BTreeMap::<String, Breakdown>::new();
            let label = tool_label(source);
            if let Some(raw_models) = merged.get("models").and_then(Json::as_array) {
                for m in raw_models.iter().filter_map(Json::as_object) {
                    let name = m.get("model").and_then(Json::as_str).unwrap_or("").trim();
                    if name.is_empty() {
                        continue;
                    }
                    // Two clients may report the same model with and without its date (UX-8).
                    let key = dashboard::model_key(m.get("model"));
                    named.entry(key.clone()).or_default().add(name, m);
                    if grouping != "model" {
                        continue;
                    }
                    let acc = model_acc.entry(key).or_default();
                    acc.total.add(name, m);
                    acc.output += m.get("outputTokens").and_then(Json::number).unwrap_or(0.0);
                    if let Some(c) = dashboard::known_cost_usd(m) {
                        *acc.cost.get_or_insert(0.0) += c;
                    }
                    if let Some((cached, inputs)) = cache_counts(m) {
                        acc.cached += cached;
                        acc.cache_inputs += inputs;
                    }
                    acc.by_tool.entry(source).or_default().add(&label, m);
                }
            }
            let history = histories.get(source).cloned().unwrap_or_else(|| vec![Json::Int(0); dates.len()]);

            let mut card = object! {
                "id" => source,
                "name" => label,
                "subtitle" => "",
                "status" => cost_status(cost, credits),
                "priceNote" => price_note(requests, unpriced, credits),
                "available" => true,
                "cost" => cost.map(Json::from).unwrap_or(Json::Null),
                "credits" => credits.map(Json::from).unwrap_or(Json::Null),
                "tokens" => tokens,
                "requests" => requests,
                "output" => output,
                "cache" => cache.map(Json::from).unwrap_or(Json::Null),
                "cacheInputs" => cache_inputs,
                "coverage" => Json::Null,
                "sessions" => sessions,
                "unpriced" => unpriced,
                "summaryIncluded" => true,
                "models" => breakdown_rows(named.into_values(), tokens),
                "history" => Json::Array(history),
            };
            attach_tool_icon(&mut card, source, &logo_bytes);
            providers.push(card.into());
        }

        let cards: Json = if grouping == "model" {
            let mut list = Vec::new();
            for (mname, acc) in model_acc {
                let Breakdown { tokens, requests, unpriced, credits, .. } = acc.total;
                if tokens <= 0.0 && requests <= 0 && credits <= 0.0 {
                    continue;
                }
                let credits = (credits > 0.0).then_some(credits);
                let cache = (acc.cache_inputs > 0.0).then(|| (acc.cached / acc.cache_inputs).min(1.0));
                let mut obj = object! {
                    "id" => format!("model:{mname}"),
                    "name" => model_title(&mname),
                    "subtitle" => "",
                    "status" => cost_status(acc.cost, credits),
                    "priceNote" => price_note(requests, unpriced, credits),
                    "available" => true,
                    "cost" => acc.cost,
                    "credits" => credits,
                    "tokens" => tokens,
                    "requests" => requests,
                    "output" => acc.output,
                    "cache" => cache,
                    "cacheInputs" => acc.cache_inputs,
                    "coverage" => Json::Null,
                    "sessions" => 0,
                    "unpriced" => unpriced,
                    "summaryIncluded" => true,
                    "models" => breakdown_rows(acc.by_tool.into_values(), tokens),
                    "history" => Json::Array(vec![]),
                };
                if let Some(a) = model_accent(&mname) {
                    obj.insert("accent", a);
                }
                list.push((acc.cost.unwrap_or_default(), tokens, credits.unwrap_or_default(), Json::from(obj)));
            }
            list.sort_by(|a, b| {
                b.0.total_cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)).then_with(|| b.2.total_cmp(&a.2))
            });
            Json::Array(list.into_iter().map(|(_, _, _, v)| v).collect())
        } else {
            Json::Null
        };

        let zone = jiff::tz::TimeZone::system();
        let stale_suffix = |at: f64| -> Option<String> {
            if at > 0.0 && now - at > 86400.0 {
                Some(format!(" · 截至 {}", dashboard::format(at, &zone, "%m/%d")))
            } else {
                None
            }
        };

        let mut entries: Vec<Json> = Vec::new();
        for (id, (at, sub, reporters)) in finalize_sub_services(merged_subs, filter.is_none()) {
            let label = sub.get("label").and_then(Json::as_str).unwrap_or(&id);
            let raw_value = sub.get("value").and_then(Json::as_str).unwrap_or("");
            let sub_stale = stale_suffix(at);
            let value = match &sub_stale {
                Some(sfx) if !raw_value.contains("截至") => format!("{raw_value}{sfx}"),
                _ => raw_value.to_string(),
            };
            let level = if sub_stale.is_some() {
                "normal"
            } else {
                sub.get("level").and_then(Json::as_str).unwrap_or("normal")
            };
            let share_level = if sub_stale.is_some() {
                "normal"
            } else {
                sub.get("shareLevel").and_then(Json::as_str).unwrap_or(level)
            };
            let percent = sub.get("percent").and_then(Json::number);
            let mut row = object! {
                "label" => label,
                "module" => id.as_str(),
                "category" => "subscription",
                "asOf" => at,
                "value" => value,
                "usageLevel" => level,
                "children" => Json::Array(normalize_detail_children(sub.get("details"))),
            };
            if let Some(pct) = percent {
                row.insert("share", (pct / 100.0).clamp(0.0, 1.0));
                row.insert("shareLevel", share_level);
            }
            if let Some(detail) = sub.get("detail").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                row.insert("detail", detail);
            }
            if let Some(raw_gauges) = sub.get("gauges").and_then(Json::as_array) {
                let gauges = hydrate_hub_gauges(raw_gauges, &logo_bytes);
                if !gauges.is_empty() {
                    row.insert("gauges", Json::Array(gauges));
                }
            }
            if let Some(confirmed) = sub.get("confirmedBy").and_then(Json::as_array) {
                row.insert("confirmedBy", Json::Array(confirmed.clone()));
            }
            if let Some(raw_accounts) = sub.get("accounts").and_then(Json::as_array)
                && raw_accounts.len() >= 2
            {
                let mut hydrated_accounts = Vec::with_capacity(raw_accounts.len());
                for acc_val in raw_accounts {
                    let Some(acc) = acc_val.as_object() else { continue };
                    let mut out_acc = acc.clone();
                    if let Some(g) = acc.get("gauges").and_then(Json::as_array) {
                        out_acc.insert("gauges", Json::Array(hydrate_hub_gauges(g, &logo_bytes)));
                    }
                    let acc_children = normalize_detail_children(acc.get("details"));
                    out_acc.remove("details");
                    out_acc.insert("children", Json::Array(acc_children));
                    hydrated_accounts.push(Json::Object(out_acc));
                }
                row.insert("accounts", Json::Array(hydrated_accounts));
            }
            if !reporters.is_empty() {
                row.insert("reportedBy", Json::Array(reporters.into_iter().map(Json::from).collect()));
            }
            attach_service_icon(&mut row, &id, &logo_bytes);
            let mut shown = Json::Object(row);
            self.shown_fingerprints(&mut shown);
            entries.push(shown);
        }
        for (id, (at, bal, reporters)) in finalize_api_services(merged_balances) {
            let label = bal.get("label").and_then(Json::as_str).unwrap_or(&id);
            let raw_value = bal.get("value").and_then(Json::as_str).unwrap_or("");
            let bal_stale = stale_suffix(at);
            let value = match &bal_stale {
                Some(sfx) if !raw_value.contains("截至") => format!("{raw_value}{sfx}"),
                _ => raw_value.to_string(),
            };
            let level = bal.get("level").and_then(Json::as_str).unwrap_or("normal");
            let mut row = object! {
                "label" => label,
                "module" => id.as_str(),
                "category" => "api",
                "asOf" => at,
                "value" => value,
                "usageLevel" => level,
                "children" => Json::Array(normalize_detail_children(bal.get("details"))),
            };
            if let Some(detail) = bal.get("detail").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                row.insert("detail", detail);
            }
            if !reporters.is_empty() {
                row.insert("reportedBy", Json::Array(reporters.into_iter().map(Json::from).collect()));
            }
            attach_service_icon(&mut row, &id, &logo_bytes);
            entries.push(row.into());
        }

        let range_label = RANGES.iter().find(|(k, _)| *k == range).map_or(range, |(_, l)| *l);
        let range_options: Vec<Json> = RANGES
            .iter()
            .map(|(k, l)| {
                object! {
                    "label" => *l,
                    "action" => Json::Array(vec![Json::from("set-range"), Json::from(*k)]),
                    "checked" => *k == range,
                    "children" => Json::Array(vec![]),
                }
                .into()
            })
            .collect();

        let date_str = latest_day.unwrap_or_else(|| dashboard::format(now, &zone, "%Y-%m-%d"));
        let updated_str = dashboard::format(now, &zone, "%H:%M");

        let mut dash = object! {
            "date" => date_str,
            "dates" => Json::Array(dates.into_iter().map(Json::from).collect()),
            "providers" => Json::Array(providers),
            "rangeKey" => range,
            "rangeLabel" => range_label,
            "chartUnit" => unit,
            "chartPositions" => positions.map_or(Json::Null, Json::Array),
            "chartPartial" => partial.map_or(Json::Null, Json::Int),
            "chartSpan" => span,
            "chartStatus" => "",
            "updated" => updated_str,
            "fetchedAt" => now,
            "showSummary" => true,
            "grouping" => grouping,
            "groupings" => Json::Array(vec![
                object! { "key" => "tool", "label" => "工具" }.into(),
                object! { "key" => "model", "label" => "模型" }.into(),
            ]),
            "cards" => cards,
            "deviceScope" => filter.unwrap_or("all"),
            "deviceList" => Json::Array(device_list),
            "hubOnline" => online_count,
            "hubTotal" => total_in_scope,
            "hubOnlineAll" => online_all,
            "hubTotalAll" => total_all,
            "hubRunning" => total_running,
            "hubOutputRate" => total_rate,
        };
        if let Some(ts_list) = times {
            dash.insert("bucketTimestamps", Json::Array(ts_list.into_iter().map(Json::from).collect()));
        }
        if filter.is_none() && total_in_scope > 1 {
            dash.insert("devices", total_in_scope - 1);
        }
        if let Some(name) = focused_name {
            dash.insert("deviceName", name);
        }
        if let Some(u) = focused_updated {
            dash.insert("deviceUpdatedAt", u);
        }

        Ok(object! {
            "schema" => 1,
            "project" => object! { "name" => "Starmeter", "url" => "https://github.com/timecatbit/starmeter" },
            "appearance" => "frosted",
            "theme" => "dark",
            "style" => "standard",
            "dashboard" => dash,
            "entries" => Json::Array(entries),
            "rangeOptions" => Json::Array(range_options),
        })
    }
}

/// A YYYY-MM-DD date as a day count, to tell how far apart two are.
fn day_number(date: &str) -> Option<i64> {
    let day = jiff::civil::Date::strptime("%Y-%m-%d", date).ok()?;
    Some(i64::from(day.since(jiff::civil::date(2000, 1, 1)).ok()?.get_days()))
}

/// A device's whole history by day and tool (its 全部 range): {date: {tool: tokens}}.
fn all_days(usage_obj: &Object) -> BTreeMap<String, BTreeMap<String, f64>> {
    let mut days: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let sources =
        usage_obj.get("ranges").and_then(|r| r.get("all")).and_then(|a| a.get("sources")).and_then(Json::as_object);
    for (source, usage) in sources.map(|s| s.iter().collect::<Vec<_>>()).unwrap_or_default() {
        if !USAGE.contains(&source.as_str()) {
            continue;
        }
        for day in usage.get("days").and_then(Json::as_array).into_iter().flatten() {
            let (Some(date), Some(tokens)) =
                (day.get("date").and_then(Json::as_str), day.get("totalTokens").and_then(Json::number))
            else {
                continue;
            };
            if tokens > 0.0 {
                *days.entry(date.to_string()).or_default().entry(source.clone()).or_default() += tokens;
            }
        }
    }
    days
}

/// A device name as the board compares names: two devices of one name told apart, one filtered by name, a reinstall
/// grouped with its old row all go by the same spelling, spaces around it and case aside (R15-27).
pub fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// How long before a new device's first report the old one may still have been heard from, in a reinstall.
const REINSTALL_OVERLAP_SECS: f64 = 300.0;

/// Devices a reinstall replaced (HUB-ACCT-2): a new device id on the same computer (its settings folder reset, the
/// system reinstalled) left the old row, which kept counting its history beside the new one's. An offline device is
/// taken for replaced by one of the same name, system and chip that the Hub first heard from after the old one went
/// quiet, and whose history is the old one's logs read again (`same_logs`). Another computer of the same name has
/// days of its own, or far more or less of each tool on the same days, or was heard from while the old one still was
/// (R15-12): a lightly used second computer is not swallowed by a busy one. One still in use after its logs were
/// copied to a new one has days of its own too. None of these is taken. {old: its replacement}.
fn replaced_devices(rows: &[Vec<Value>], now: f64, overlay: Option<&OnlineOverlay>) -> HashMap<String, String> {
    replaced_among(rows, now, overlay, |row: &[Value]| database::text(&row[10]).map(Cow::Borrowed))
}

/// `replaced_devices` over rows that may leave the uploads out (`device_heads`): `history` gives a device's upload,
/// read only for a device that may have been replaced (gone quiet, its name shared) and for the ones that may have
/// replaced it.
fn replaced_among<'a>(
    rows: &'a [Vec<Value>],
    now: f64,
    overlay: Option<&OnlineOverlay>,
    history: impl Fn(&'a [Value]) -> Option<Cow<'a, str>>,
) -> HashMap<String, String> {
    struct Seen<'a> {
        id: String,
        online: bool,
        first: f64,
        last: f64,
        row: &'a [Value],
    }
    let mut groups: HashMap<(String, String, String), Vec<Seen>> = HashMap::new();
    for row in rows {
        let id = database::text(&row[0]).unwrap_or("").to_string();
        let name = name_key(database::text(&row[1]).unwrap_or(""));
        let os = database::text(&row[2]).unwrap_or("").to_string();
        let arch = database::text(&row[3]).unwrap_or("").to_string();
        if id.is_empty() || name.is_empty() || os.is_empty() {
            continue;
        }
        let heartbeat = database::double(&row[5]).unwrap_or(0.0);
        let usage_at = database::double(&row[6]).unwrap_or(0.0);
        // The Hub's own record of a device's last heartbeat is written now and then; what it heard last is in memory.
        let (online, seen) = overlay
            .and_then(|m| m.get(&id))
            .map_or((heartbeat > 0.0 && now - heartbeat <= ONLINE_TIMEOUT_SECS, 0.0), |&(on, seen, _, _)| (on, seen));
        groups.entry((name, os, arch)).or_default().push(Seen {
            id,
            online,
            first: row.get(13).and_then(database::double).unwrap_or(0.0),
            last: heartbeat.max(usage_at).max(seen),
            row,
        });
    }
    let mut replaced = HashMap::new();
    // Only names more than one device goes by, one of them quiet: a device still heard from replaced nothing.
    for group in groups.values().filter(|group| group.len() > 1 && group.iter().any(|d| !d.online)) {
        // Each history read once, when needed.
        let days: Vec<std::cell::OnceCell<BTreeMap<String, BTreeMap<String, f64>>>> =
            group.iter().map(|_| std::cell::OnceCell::new()).collect();
        let days_of = |i: usize| {
            days[i].get_or_init(|| {
                history(group[i].row)
                    .and_then(|s| Json::parse_str(&s).ok())
                    .and_then(|v| v.as_object().map(all_days))
                    .unwrap_or_default()
            })
        };
        for (o, old) in group.iter().enumerate().filter(|(_, d)| !d.online) {
            let Some(last_day) = days_of(o).keys().next_back().and_then(|date| day_number(date)) else { continue };
            let newer = group
                .iter()
                .enumerate()
                .filter(|(n, d)| *n != o && d.last > old.last)
                .filter(|(_, d)| d.first <= 0.0 || d.first + REINSTALL_OVERLAP_SECS >= old.last)
                .filter(|(n, _)| same_logs(days_of(o), days_of(*n), last_day))
                .max_by(|a, b| a.1.last.total_cmp(&b.1.last));
            if let Some((_, newer)) = newer {
                replaced.insert(old.id.clone(), newer.id.clone());
            }
        }
    }
    replaced
}

/// Whether `theirs` is `ours` read again (R15-12): every tool of every day in our last 30 (to `last_day`) there, as
/// much on our last day (they went on that day) and about as much before it; of our older days, the ones they still
/// have about as much (the rest may have been cleaned from disk). Two days at least to judge by: one day is too
/// little to tell the same logs from another computer's.
fn same_logs(
    ours: &BTreeMap<String, BTreeMap<String, f64>>,
    theirs: &BTreeMap<String, BTreeMap<String, f64>>,
    last_day: i64,
) -> bool {
    let about = |mine: f64, other: f64| other >= mine * 0.95 && other <= mine * 1.5;
    let mut compared = 0;
    for (date, tools) in ours {
        let Some(day) = day_number(date) else { continue };
        let read = theirs.get(date);
        if day + 30 >= last_day {
            let all_there = tools.iter().all(|(tool, tokens)| {
                let other = read.and_then(|t| t.get(tool)).copied().unwrap_or(0.0);
                if day == last_day { other >= tokens * 0.95 } else { about(*tokens, other) }
            });
            if !all_there {
                return false;
            }
            compared += 1;
        } else if let Some(read) = read {
            let mut kept = false;
            for (tool, tokens) in tools {
                if let Some(other) = read.get(tool) {
                    if !about(*tokens, *other) {
                        return false;
                    }
                    kept = true;
                }
            }
            compared += usize::from(kept);
        }
    }
    compared >= 2
}

/// Builds a compact hourly token sparkline for a single device's `today` range (`DESIGN.md` §3.1). Its today is
/// judged as the totals judge it, in the zone its upload names for the whole payload when today names none: on a
/// day the clocks change it lasts 23 or 25 hours, not 24 (R15-27).
fn device_today_hours(usage_obj: &Object, last_usage_at: f64, now: f64) -> Vec<i64> {
    let Some(today_obj) = usage_obj.get("ranges").and_then(|r| r.get("today")).and_then(Json::as_object) else {
        return Vec::new();
    };
    if !range_is_fresh_in_payload(usage_obj, today_obj, "today", last_usage_at, now) {
        return Vec::new();
    }
    let Some(sources) = today_obj.get("sources").and_then(Json::as_object) else {
        return Vec::new();
    };
    let mut buckets: BTreeMap<i64, f64> = BTreeMap::new();
    let mut min_ts = i64::MAX;
    let mut max_ts = i64::MIN;
    for (source, usage) in sources.iter() {
        if !USAGE.contains(&source.as_str()) {
            continue;
        }
        let Some(hours) = usage.get("hours").and_then(Json::as_array) else { continue };
        for h in hours.iter().filter_map(Json::as_object) {
            let Some(ts) = h.get("timestamp").and_then(Json::integer) else { continue };
            let tok = h.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
            *buckets.entry(ts).or_default() += tok;
            min_ts = min_ts.min(ts);
            max_ts = max_ts.max(ts);
        }
    }
    if min_ts > max_ts || buckets.is_empty() {
        return Vec::new();
    }
    let start =
        today_obj.get("start").and_then(Json::number).map(|s| ((s as i64) / 3600) * 3600).unwrap_or(min_ts).min(min_ts);
    // Up to the hour under way (not only the last hour used), so every device's line ends at now.
    let now_hour = ((now as i64) / 3600) * 3600;
    let end = max_ts.max(now_hour).min(start + 23 * 3600);
    let mut series = Vec::new();
    let mut cur = start;
    while cur <= end && series.len() < 24 {
        series.push(buckets.get(&cur).copied().unwrap_or(0.0).round() as i64);
        cur += 3600;
    }
    series
}

/// Canonicalizes cache fields on one device's `summary` and `models` BEFORE multi-device `merge_usage`
/// (`HUB-CACHE-INPUT-1`, `HUB-CACHE-MERGE-1`):
/// - Picks a single canonical read count and eligible-input count per row so aliases within one row are never
///   double-counted and different aliases across devices sum together cleanly.
/// - Rows that omit all cache-read fields are treated as unmeasured (contributing 0 to both numerator and denominator)
///   so they never turn into fake 0% readings or dilute other devices' measured cache hit rates.
fn normalize_cache_row(row: &mut Object) {
    let mut read_opt: Option<f64> = None;
    for k in ["cacheReadInputTokens", "cachedInputTokens", "cacheReadTokens"] {
        if let Some(v) = row.get(k).and_then(Json::number) {
            let clamped = v.max(0.0);
            if clamped > 0.0 {
                read_opt = Some(clamped);
                break;
            }
            read_opt.get_or_insert(0.0);
        }
    }
    let elig_opt = ["cacheEligibleInputTokens", "inputTokens"]
        .into_iter()
        .find_map(|k| row.get(k).and_then(Json::number))
        .map(|v| v.max(0.0));
    for k in [
        "cacheReadInputTokens",
        "cachedInputTokens",
        "cacheReadTokens",
        "cacheEligibleInputTokens",
        "cacheMeasuredReadTokens",
        "cacheMeasuredInputTokens",
    ] {
        row.remove(k);
    }
    if let (Some(read), Some(elig)) = (read_opt, elig_opt)
        && elig > 0.0
    {
        row.insert("cacheMeasuredReadTokens", read);
        row.insert("cacheMeasuredInputTokens", elig);
    }
}

fn normalize_usage_fields(usage: &Object) -> Object {
    let mut out = usage.clone();
    if let Some(summary) = out.get_mut("summary").and_then(Json::as_object_mut) {
        normalize_cache_row(summary);
        dashboard::normalize_cost(summary);
    }
    if let Some(Json::Array(models)) = out.get_mut("models") {
        for row in models.iter_mut().filter_map(Json::as_object_mut) {
            normalize_cache_row(row);
            dashboard::normalize_cost(row);
        }
    }
    out
}

/// Extracts measured `(cache_read, cache_eligible_inputs)` after per-device canonicalization.
fn cache_counts(obj: &Object) -> Option<(f64, f64)> {
    let read = obj.get("cacheMeasuredReadTokens").and_then(Json::number)?;
    let inputs = obj.get("cacheMeasuredInputTokens").and_then(Json::number)?;
    (inputs > 0.0).then_some((read.max(0.0), inputs))
}

fn cost_status(cost: Option<f64>, credits: Option<f64>) -> &'static str {
    if cost.is_none() && credits.is_none() { "费用待定价" } else { "已同步" }
}

fn price_note(requests: i64, unpriced: i64, credits: Option<f64>) -> Option<String> {
    (unpriced > 0 && unpriced < requests && credits.is_none()).then(|| format!("{unpriced} 次未定价"))
}

#[derive(Default)]
struct Breakdown {
    name: String,
    weight: f64,
    tokens: f64,
    credits: f64,
    requests: i64,
    unpriced: i64,
}

impl Breakdown {
    fn add(&mut self, name: &str, row: &Object) {
        let count = |key| row.get(key).and_then(Json::number).unwrap_or(0.0).max(0.0);
        let (tokens, credits) = (count("totalTokens"), count("credits"));
        // Use the busiest spelling. Prefer a Token spelling to one measured only in Credits.
        if self.name.is_empty()
            || (tokens > 0.0 && (self.tokens == 0.0 || tokens > self.weight))
            || (tokens == 0.0 && self.tokens == 0.0 && credits > self.weight)
        {
            self.name = name.to_string();
            self.weight = if tokens > 0.0 { tokens } else { credits };
        }
        self.tokens += tokens;
        self.credits += credits;
        self.requests = self.requests.saturating_add(count("requests").round() as i64);
        self.unpriced = self.unpriced.saturating_add(count("unpricedRequests").round() as i64);
    }
}

/// Tools under a model and models under a tool use separate denominators for Token and Credits.
fn breakdown_rows(rows: impl Iterator<Item = Breakdown>, tokens: f64) -> Json {
    let mut rows: Vec<_> = rows.filter(|r| r.tokens > 0.0 || r.credits > 0.0).collect();
    let credits = rows.iter().filter(|r| r.tokens == 0.0).map(|r| r.credits).sum::<f64>();
    rows.sort_by(|a, b| b.tokens.total_cmp(&a.tokens).then_with(|| b.credits.total_cmp(&a.credits)));
    Json::Array(
        rows.into_iter()
            .map(|r| {
                let share = if r.tokens > 0.0 {
                    if tokens > 0.0 { (r.tokens / tokens).min(1.0) } else { 0.0 }
                } else {
                    r.credits / credits
                };
                let mut row = object! { "name" => r.name, "tokens" => r.tokens, "share" => share };
                if r.credits > 0.0 {
                    row.insert("credits", r.credits);
                } else if r.unpriced > 0 {
                    row.insert(
                        "priceNote",
                        price_note(r.requests, r.unpriced, None).unwrap_or_else(|| "未定价".into()),
                    );
                }
                row.into()
            })
            .collect(),
    )
}

#[derive(Default)]
struct ModelCardAcc {
    total: Breakdown,
    output: f64,
    cost: Option<f64>,
    cached: f64,
    cache_inputs: f64,
    by_tool: BTreeMap<&'static str, Breakdown>,
}

fn tool_label(key: &str) -> String {
    MODULES.iter().find(|m| m.key == key).map_or_else(|| key.to_string(), |m| m.label.clone())
}

fn attach_tool_icon(card: &mut Object, key: &str, logo_bytes: &impl Fn(&str) -> Option<&'static [u8]>) {
    let logo = match key {
        "magpie" => Some(("magpie.svg", true)),
        "opencodex" => Some(("opencodex.svg", true)),
        "claude" => Some(("claude.svg", false)),
        "codex" => Some(("openai.svg", true)),
        "opencode" => Some(("opencode.svg", true)),
        "workbuddy" => Some(("workbuddy.svg", true)),
        "qoder" => Some(("qoder.svg", true)),
        "gemini" => Some(("gemini.svg", false)),
        "cursor" => Some(("cursor.svg", true)),
        "deepseek-harness" => Some(("deepseek.svg", false)),
        _ => None,
    };
    if let Some((file, template)) = logo
        && let Some(bytes) = logo_bytes(file)
    {
        card.insert("image", base64_encode(bytes));
        card.insert("template", template);
    } else if key == "opencodex" {
        card.insert("symbol", "network");
    }
}

fn attach_service_icon(row: &mut Object, module: &str, logo_bytes: &impl Fn(&str) -> Option<&'static [u8]>) {
    let logo = catalog::SERVICES.iter().find(|s| s.key == module).and_then(|s| brand_logo(s.brand)).or(match module {
        "deepseek" | "deepseek-api" => Some(("deepseek.svg", false)),
        _ => None,
    });
    if let Some((file, template)) = logo
        && let Some(bytes) = logo_bytes(file)
    {
        row.insert("image", base64_encode(bytes));
        row.insert("template", template);
    }
}

type MergedService = (f64, Object, Vec<String>);

fn service_richness(obj: &Object) -> usize {
    let gauges = obj.get("gauges").and_then(Json::as_array).map_or(0, Vec::len);
    let details = obj.get("details").and_then(Json::as_array).map_or(0, Vec::len);
    gauges + details
}

fn push_unique_name(list: &mut Vec<String>, name: &str) {
    if !name.is_empty() && !list.iter().any(|n| n == name) {
        list.push(name.to_string());
    }
}

#[derive(Clone)]
struct MergedApiKey {
    fingerprint: String,
    label: String,
    kind: String,
    amount: Option<f64>,
    currency: String,
    value: String,
    failed: bool,
    at: f64,
    detail: Option<String>,
    details: Vec<Json>,
    reporters: Vec<String>,
}

#[derive(Default)]
struct ApiServiceMerge {
    id: String,
    label: String,
    latest_at: f64,
    legacy_entries: Vec<(String, f64, Object)>,
    keys: HashMap<String, MergedApiKey>,
}

fn merge_api_items(target: &mut HashMap<String, ApiServiceMerge>, items: &[Json], at: f64, device_name: &str) {
    for raw in items {
        let Some(obj) = raw.as_object() else { continue };
        let Some(id) = obj.get("id").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let svc = target.entry(id.to_string()).or_insert_with(|| ApiServiceMerge {
            id: id.to_string(),
            label: obj.get("label").and_then(Json::as_str).unwrap_or(id).to_string(),
            ..ApiServiceMerge::default()
        });
        if at > svc.latest_at {
            svc.latest_at = at;
            if let Some(l) = obj.get("label").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                svc.label = l.to_string();
            }
        }

        if let Some(raw_keys) = obj.get("keys").and_then(Json::as_array).filter(|a| !a.is_empty()) {
            for (idx, key_val) in raw_keys.iter().enumerate() {
                let Some(kobj) = key_val.as_object() else { continue };
                let fp = kobj
                    .get("fingerprint")
                    .and_then(Json::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("legacy:{device_name}:{idx}"));
                let key_at =
                    kobj.get("asOf").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(at);
                let failed = kobj.get("failed").is_some_and(Json::is_truthy);
                let details = kobj.get("details").and_then(Json::as_array).cloned().unwrap_or_default();
                let incoming_label = kobj.get("label").and_then(Json::as_str).unwrap_or("默认").trim().to_string();
                let incoming_kind = kobj.get("kind").and_then(Json::as_str).unwrap_or("status").to_string();
                let incoming_amount = kobj.get("amount").filter(|v| v.as_bool().is_none()).and_then(Json::number);
                let incoming_currency = kobj.get("currency").and_then(Json::as_str).unwrap_or("").to_string();
                let incoming_value = kobj.get("value").and_then(Json::as_str).unwrap_or("").to_string();
                let incoming_detail =
                    kobj.get("detail").and_then(Json::as_str).filter(|s| !s.is_empty()).map(String::from);

                if let Some(existing) = svc.keys.get_mut(&fp) {
                    push_unique_name(&mut existing.reporters, device_name);
                    let rank_new = (if failed { 0 } else { 1 }, key_at, details.len());
                    let rank_old = (if existing.failed { 0 } else { 1 }, existing.at, existing.details.len());
                    if rank_new.0 > rank_old.0
                        || (rank_new.0 == rank_old.0 && rank_new.1 > rank_old.1)
                        || (rank_new.0 == rank_old.0
                            && (rank_new.1 - rank_old.1).abs() < 1e-6
                            && rank_new.2 > rank_old.2)
                    {
                        if !incoming_label.is_empty() && (incoming_label != "默认" || existing.label == "默认") {
                            existing.label = incoming_label;
                        }
                        existing.kind = incoming_kind;
                        existing.amount = incoming_amount;
                        existing.currency = incoming_currency;
                        existing.value = incoming_value;
                        existing.failed = failed;
                        existing.at = key_at;
                        existing.detail = incoming_detail;
                        existing.details = details;
                    }
                } else {
                    let mut reps = Vec::new();
                    push_unique_name(&mut reps, device_name);
                    svc.keys.insert(
                        fp.clone(),
                        MergedApiKey {
                            fingerprint: fp,
                            label: if incoming_label.is_empty() { "默认".into() } else { incoming_label },
                            kind: incoming_kind,
                            amount: incoming_amount,
                            currency: incoming_currency,
                            value: incoming_value,
                            failed,
                            at: key_at,
                            detail: incoming_detail,
                            details,
                            reporters: reps,
                        },
                    );
                }
            }
        } else {
            svc.legacy_entries.push((device_name.to_string(), at, obj.clone()));
        }
    }
}

/// How much newer a switched-away or stale reading must be to win over a live one (HUB-ACCT-4).
const LIVE_MARGIN_SECS: f64 = 600.0;

/// The keys of a service whose figure is the account's, not the key's, counted once per account (HUB-ACCT-1):
/// DeepSeek's and Kimi's balances, Claude's spend this month (its organization's). Two keys of one account read
/// the same figure, so keys reading the same amount in the same currency within half an hour are one account. Other
/// services' keys each count. A key whose last refresh failed still shows its last reading and is matched by it like
/// any other, so one failed read doesn't double the total (R15-10); of one account's keys a successful reading is the
/// one counted, then the newest. Returns the keys counted and, for each key left out, the label of the one counted.
fn same_account_once<'a>(service: &str, keys: &[&'a MergedApiKey]) -> (Vec<&'a MergedApiKey>, HashMap<String, String>) {
    let mut left_out = HashMap::new();
    if !matches!(service, "deepseek" | "kimi-api" | "claude-api") {
        return (keys.to_vec(), left_out);
    }
    let mut order: Vec<&MergedApiKey> = keys.to_vec();
    order.sort_by(|a, b| a.failed.cmp(&b.failed).then_with(|| b.at.total_cmp(&a.at)));
    let mut counted: Vec<&MergedApiKey> = Vec::new();
    for key in order {
        let amount = key.amount.unwrap_or(0.0);
        let same = counted.iter().find(|k| {
            k.currency == key.currency
                && (k.amount.unwrap_or(0.0) - amount).abs() < 0.005
                && (k.at - key.at).abs() <= 1800.0
        });
        match same {
            Some(k) => {
                left_out.insert(key.fingerprint.clone(), k.label.clone());
            }
            None => counted.push(key),
        }
    }
    (counted, left_out)
}

fn finalize_api_services(mut map: HashMap<String, ApiServiceMerge>) -> Vec<(String, MergedService)> {
    let mut ordered = Vec::with_capacity(map.len());
    for service in catalog::SERVICES {
        if let Some(svc) = map.remove(service.key) {
            ordered.push(svc);
        }
    }
    let mut rest: Vec<ApiServiceMerge> = map.into_values().collect();
    rest.sort_by(|a, b| a.id.cmp(&b.id));
    ordered.extend(rest);

    ordered
        .into_iter()
        .map(|mut svc| {
            let id = svc.id.clone();
            if svc.keys.is_empty() {
                svc.legacy_entries.sort_by(|a, b| {
                    b.1.total_cmp(&a.1)
                        .then_with(|| service_richness(&b.2).cmp(&service_richness(&a.2)))
                        .then_with(|| a.0.cmp(&b.0))
                });
                let (at, obj, reps) = if let Some((dev, leg_at, leg_obj)) = svc.legacy_entries.into_iter().next() {
                    (leg_at, leg_obj, vec![dev])
                } else {
                    (
                        svc.latest_at,
                        object! { "id" => id.as_str(), "label" => svc.label.as_str(), "value" => "" },
                        vec![],
                    )
                };
                return (id, (at, obj, reps));
            }
            let mut keys: Vec<MergedApiKey> = svc.keys.into_values().collect();
            keys.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));

            // Disambiguate colliding key labels (e.g. two devices both having a "默认" key).
            let mut label_counts: HashMap<String, usize> = HashMap::new();
            for k in &keys {
                *label_counts.entry(k.label.clone()).or_default() += 1;
            }
            for k in &mut keys {
                if label_counts.get(&k.label).copied().unwrap_or(0) > 1
                    && let Some(first_dev) = k.reporters.first()
                {
                    k.label = format!("{} · {}", k.label, first_dev);
                }
            }

            // Recompute headline across all deduplicated structured keys only (never blindly sum unattributable legacy
            // devices whose key ownership is unknown, `R14-07`).
            let mut headline = String::new();
            let mut counted_with: HashMap<String, String> = HashMap::new();
            for (kind, prefix) in [("balance", "余额 "), ("spend", "本月已用 ")] {
                let matched: Vec<&MergedApiKey> =
                    keys.iter().filter(|k| k.kind == kind && k.amount.is_some()).collect();
                if matched.is_empty() {
                    continue;
                }
                let (counted, left_out) = same_account_once(&id, &matched);
                let mut totals: BTreeMap<String, f64> = BTreeMap::new();
                for k in &counted {
                    *totals.entry(k.currency.clone()).or_default() += k.amount.unwrap_or(0.0);
                }
                // How many keys, as on the panel; the total and its failure mark go by the readings counted.
                let count = if matched.len() > 1 { format!(" ({})", matched.len()) } else { String::new() };
                let parts: Vec<String> =
                    totals.iter().map(|(cur, total)| starmeter_core::rows::money_text(*total, cur)).collect();
                let failed = counted.iter().any(|k| k.failed);
                counted_with = left_out;
                headline =
                    starmeter_core::rows::with_failure(&format!("{prefix}{}{count}", parts.join(" · ")), true, failed);
                break;
            }
            if headline.is_empty() {
                let mut texts: Vec<String> = Vec::new();
                for k in &keys {
                    if !k.value.is_empty() && !texts.contains(&k.value) {
                        texts.push(k.value.clone());
                    }
                }
                headline = if texts.len() == 1 { texts.remove(0) } else { format!("{} 把 Key", keys.len()) };
            }

            let mut detail_rows = Vec::with_capacity(keys.len() + svc.legacy_entries.len());
            let mut keys_json = Vec::with_capacity(keys.len());
            let mut adopted_reporters: Vec<String> = Vec::new();
            for k in &keys {
                for rep in &k.reporters {
                    push_unique_name(&mut adopted_reporters, rep);
                }
                let mut row = object! {
                    "label" => k.label.as_str(),
                    "value" => k.value.as_str(),
                };
                // A key counted with another, as the panel says of keys of one Team (R15-10).
                let once = counted_with
                    .get(&k.fingerprint)
                    .map(|other| format!("与「{other}」同一账号（读数相同），合计只算一次"));
                let detail = match (k.detail.as_deref(), once) {
                    (Some(d), Some(note)) => Some(format!("{d} · {note}")),
                    (Some(d), None) => Some(d.to_string()),
                    (None, note) => note,
                };
                if let Some(d) = detail {
                    row.insert("detail", d);
                }
                if !k.details.is_empty() {
                    row.insert("children", Json::Array(k.details.clone()));
                }
                if !k.reporters.is_empty() {
                    row.insert("reportedBy", Json::Array(k.reporters.iter().cloned().map(Json::from).collect()));
                }
                detail_rows.push(Json::Object(row));

                let mut kj = object! {
                    "fingerprint" => k.fingerprint.as_str(),
                    "label" => k.label.as_str(),
                    "kind" => k.kind.as_str(),
                    "value" => k.value.as_str(),
                    "failed" => k.failed,
                    "asOf" => k.at,
                    "reportedBy" => Json::Array(k.reporters.iter().cloned().map(Json::from).collect()),
                };
                if let Some(a) = k.amount {
                    kj.insert("amount", a);
                }
                if !k.currency.is_empty() {
                    kj.insert("currency", k.currency.as_str());
                }
                keys_json.push(Json::Object(kj));
            }

            // Preserve unattributable legacy-client readings per device in details without folding them into the total (`R14-07`).
            svc.legacy_entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for (dev, leg_at, leg_obj) in svc.legacy_entries {
                let leg_val = leg_obj.get("value").and_then(Json::as_str).unwrap_or("");
                let mut row = object! {
                    "label" => format!("{dev}（旧版）"),
                    "value" => leg_val,
                    "detail" => "旧版上报，未并入合计",
                    "asOf" => leg_at,
                    "reportedBy" => Json::Array(vec![Json::from(dev.as_str())]),
                };
                if let Some(children) = leg_obj.get("details").and_then(Json::as_array).filter(|a| !a.is_empty()) {
                    row.insert("children", Json::Array(children.clone()));
                }
                detail_rows.push(Json::Object(row));
            }

            // Timestamp and top-level reporters reflect the adopted structured keys forming the headline (`R14-07`).
            let latest_at = keys.iter().map(|k| k.at).fold(0.0_f64, f64::max);
            let obj = object! {
                "id" => id.as_str(),
                "label" => svc.label.as_str(),
                "value" => headline,
                "level" => "normal",
                "details" => Json::Array(detail_rows),
                "keys" => Json::Array(keys_json),
            };
            (id, (latest_at, obj, adopted_reporters))
        })
        .collect()
}

#[derive(Clone)]
struct ExhaustionConfirmation {
    device_id: String,
    device: String,
    as_of: f64,
}

fn push_confirmation(list: &mut Vec<ExhaustionConfirmation>, device_id: &str, device: &str, as_of: f64) {
    if device_id.is_empty() && device.is_empty() {
        return;
    }
    if let Some(existing) = list.iter_mut().find(|c| {
        if !device_id.is_empty() && !c.device_id.is_empty() { c.device_id == device_id } else { c.device == device }
    }) {
        if as_of > existing.as_of {
            existing.as_of = as_of;
        }
        if !device.is_empty() {
            existing.device = device.to_string();
        }
    } else {
        list.push(ExhaustionConfirmation { device_id: device_id.to_string(), device: device.to_string(), as_of });
    }
}

fn confirmations_json(list: &[ExhaustionConfirmation]) -> Json {
    Json::Array(
        list.iter()
            .map(|c| {
                let mut obj = object! {
                    "device" => c.device.as_str(),
                    "asOf" => c.as_of,
                };
                if !c.device_id.is_empty() {
                    obj.insert("id", c.device_id.as_str());
                }
                Json::Object(obj)
            })
            .collect(),
    )
}

fn is_stale_sub_value(value: &str) -> bool {
    if [
        "截至",
        "刷新失败",
        "刷新失敗",
        "待更新",
        "待同步",
        "过期",
        "過期",
        "离线",
        "離線",
        "未发现",
        "未發現",
        "打开",
        "打開",
        "已标记",
        "已標記",
    ]
    .iter()
    .any(|needle| value.contains(needle))
    {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    ["as of", "failed", "stale", "pending", "offline", "not found", "open "].iter().any(|needle| lower.contains(needle))
}

fn parse_max_percent(value: &str) -> Option<f64> {
    let bytes = value.as_bytes();
    let mut best: Option<f64> = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let mut start = i;
            let mut saw_dot = false;
            while start > 0 {
                let c = bytes[start - 1];
                if c.is_ascii_digit() {
                    start -= 1;
                } else if c == b'.' && !saw_dot {
                    saw_dot = true;
                    start -= 1;
                } else {
                    break;
                }
            }
            if start < i
                && let Ok(v) = value[start..i].parse::<f64>()
                && v.is_finite()
            {
                best = Some(best.map_or(v, |cur| cur.max(v)));
            }
        }
        i += 1;
    }
    best
}

fn gauge_identity(obj: &Object) -> (String, String) {
    let group = obj.get("group").and_then(Json::as_str).unwrap_or("").trim().to_string();
    let label = obj.get("label").and_then(Json::as_str).unwrap_or("").trim().to_string();
    (group, label)
}

#[derive(Clone, Default)]
struct ExhaustionTracker {
    account: Vec<ExhaustionConfirmation>,
    gauges: HashMap<(String, String), Vec<ExhaustionConfirmation>>,
    /// The newest live reading of the account, and of each window, that showed it not used up: a confirmation older
    /// than that is out of date, the limit has reset since (R15-13).
    account_cleared: f64,
    gauges_cleared: HashMap<(String, String), f64>,
}

struct SubReadingMeta<'a> {
    value: &'a str,
    percent: Option<f64>,
    level: &'a str,
    stale: bool,
    switched: bool,
    gauges: &'a [Json],
    device_id: &'a str,
    device_name: &'a str,
    as_of: f64,
}

impl ExhaustionTracker {
    fn record(&mut self, meta: &SubReadingMeta<'_>) {
        if meta.stale || meta.switched || is_stale_sub_value(meta.value) {
            return;
        }
        for g in meta.gauges {
            let Some(gobj) = g.as_object() else { continue };
            let Some(used) = gobj.get("used").and_then(Json::number) else { continue };
            let glevel = gobj.get("level").and_then(Json::as_str).unwrap_or("");
            let key = gauge_identity(gobj);
            if used >= 100.0 && (glevel == "critical" || meta.level == "critical") {
                push_confirmation(self.gauges.entry(key).or_default(), meta.device_id, meta.device_name, meta.as_of);
            } else {
                let cleared = self.gauges_cleared.entry(key).or_default();
                *cleared = cleared.max(meta.as_of);
            }
        }
        if reads_used_up(meta.value, meta.percent, meta.level) {
            push_confirmation(&mut self.account, meta.device_id, meta.device_name, meta.as_of);
        } else {
            self.account_cleared = self.account_cleared.max(meta.as_of);
        }
    }

    /// Who confirms the account used up, as of the reading shown: no one when that reading is stale, switched away
    /// from or not used up itself, and none older than a later reading that showed it not used up (R15-13, R17-04).
    /// A reading below the limit read in the same second as a used-up one is not later: when the used-up one is shown,
    /// its own computer still confirms it.
    fn account_confirmed(&self, shown_live: bool) -> Json {
        let current: Vec<ExhaustionConfirmation> = if shown_live {
            self.account.iter().filter(|c| c.as_of >= self.account_cleared).cloned().collect()
        } else {
            Vec::new()
        };
        confirmations_json(&current)
    }

    fn annotate_gauges(&self, gauges: &[Json], shown_live: bool) -> Vec<Json> {
        gauges
            .iter()
            .map(|g| {
                let Some(obj) = g.as_object() else { return g.clone() };
                let used = obj.get("used").and_then(Json::number);
                if used.is_some_and(|u| u >= 100.0) {
                    let mut cloned = obj.clone();
                    let key = gauge_identity(obj);
                    let cleared = self.gauges_cleared.get(&key).copied().unwrap_or(0.0);
                    let current: Vec<ExhaustionConfirmation> = if shown_live {
                        self.gauges.get(&key).into_iter().flatten().filter(|c| c.as_of >= cleared).cloned().collect()
                    } else {
                        Vec::new()
                    };
                    cloned.insert("confirmedBy", confirmations_json(&current));
                    Json::Object(cloned)
                } else {
                    g.clone()
                }
            })
            .collect()
    }
}

#[derive(Clone)]
struct MergedSubAccount {
    fingerprint: String,
    label: String,
    value: String,
    percent: Option<f64>,
    level: String,
    share_level: Option<String>,
    detail: Option<String>,
    stale: bool,
    switched: bool,
    at: f64,
    gauges: Vec<Json>,
    details: Vec<Json>,
    reporters: Vec<String>,
    confirmed: ExhaustionTracker,
}

/// A reading that says the account is used up, as a confirmation of it is counted: critical, at 100% or more.
fn reads_used_up(value: &str, percent: Option<f64>, level: &str) -> bool {
    level == "critical" && percent.or_else(|| parse_max_percent(value)).is_some_and(|p| p >= 100.0)
}

impl MergedSubAccount {
    /// The reading shown is how the account reads now: not stale, not switched away from, and not a placeholder such
    /// as 待同步 or 打开 Antigravity 后显示 that a computer sends without marking it stale. A placeholder newer than a
    /// used-up reading carried that reading's confirmations, contradicting what it shows (R17-04).
    fn shown_live(&self) -> bool {
        !(self.stale || self.switched || is_stale_sub_value(&self.value))
    }

    /// Who confirms the account used up: only when the reading shown says so itself. One below the limit that won the
    /// headline (newer, or as new and with more to show) has no confirmers (R17-04).
    fn confirmed_by(&self) -> Json {
        self.confirmed.account_confirmed(self.shown_live() && reads_used_up(&self.value, self.percent, &self.level))
    }

    /// The windows shown, each used up one with who confirms it, as of the reading shown.
    fn annotated_gauges(&self) -> Vec<Json> {
        self.confirmed.annotate_gauges(&self.gauges, self.shown_live())
    }
}

#[derive(Default)]
struct SubServiceMerge {
    id: String,
    label: String,
    latest_at: f64,
    legacy_entries: Vec<(String, String, f64, Object)>,
    accounts: HashMap<String, MergedSubAccount>,
}

fn merge_sub_items(
    target: &mut HashMap<String, SubServiceMerge>,
    items: &[Json],
    at: f64,
    device_id: &str,
    device_name: &str,
) {
    for raw in items {
        let Some(obj) = raw.as_object() else { continue };
        let Some(id) = obj.get("id").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let svc = target.entry(id.to_string()).or_insert_with(|| SubServiceMerge {
            id: id.to_string(),
            label: obj.get("label").and_then(Json::as_str).unwrap_or(id).to_string(),
            ..SubServiceMerge::default()
        });
        if at > svc.latest_at {
            svc.latest_at = at;
            if let Some(l) = obj.get("label").and_then(Json::as_str).filter(|s| !s.is_empty()) {
                svc.label = l.to_string();
            }
        }

        if let Some(raw_accounts) = obj.get("accounts").and_then(Json::as_array).filter(|a| !a.is_empty()) {
            for (idx, acc_val) in raw_accounts.iter().enumerate() {
                let Some(aobj) = acc_val.as_object() else { continue };
                let fp = aobj
                    .get("fingerprint")
                    .and_then(Json::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("legacy:{device_name}:{idx}"));
                let acc_at =
                    aobj.get("asOf").and_then(Json::number).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(at);
                let stale = aobj.get("stale").is_some_and(Json::is_truthy);
                let switched = aobj.get("switched").is_some_and(Json::is_truthy);
                let gauges = aobj.get("gauges").and_then(Json::as_array).cloned().unwrap_or_default();
                let details = aobj.get("details").and_then(Json::as_array).cloned().unwrap_or_default();
                let incoming_label = aobj.get("label").and_then(Json::as_str).unwrap_or("").trim().to_string();
                let incoming_value = aobj.get("value").and_then(Json::as_str).unwrap_or("").to_string();
                let incoming_pct = aobj.get("percent").and_then(Json::number);
                let incoming_level = aobj.get("level").and_then(Json::as_str).unwrap_or("normal").to_string();
                let incoming_share_level = aobj.get("shareLevel").and_then(Json::as_str).map(String::from);
                let incoming_detail =
                    aobj.get("detail").and_then(Json::as_str).filter(|s| !s.is_empty()).map(String::from);

                let confirm_meta = SubReadingMeta {
                    value: &incoming_value,
                    percent: incoming_pct,
                    level: &incoming_level,
                    stale,
                    switched,
                    gauges: &gauges,
                    device_id,
                    device_name,
                    as_of: acc_at,
                };

                if let Some(existing) = svc.accounts.get_mut(&fp) {
                    push_unique_name(&mut existing.reporters, device_name);
                    existing.confirmed.record(&confirm_meta);
                    if existing.label.is_empty() && !incoming_label.is_empty() {
                        existing.label = incoming_label.clone();
                    }
                    // A live reading over a stale or switched-away one, unless that one is more than ten minutes newer
                    // (a computer offline for days with the account still signed in, another that used it an hour ago,
                    // HUB-ACCT-4); else the newer, then the richer.
                    let live_new = !(stale || switched);
                    let live_old = !(existing.stale || existing.switched);
                    let richer = gauges.len() + details.len() > existing.gauges.len() + existing.details.len();
                    let better = if live_new != live_old {
                        if live_new {
                            acc_at + LIVE_MARGIN_SECS >= existing.at
                        } else {
                            acc_at > existing.at + LIVE_MARGIN_SECS
                        }
                    } else {
                        acc_at > existing.at || ((acc_at - existing.at).abs() < 1e-6 && richer)
                    };
                    if better {
                        if !incoming_label.is_empty() {
                            existing.label = incoming_label;
                        }
                        existing.value = incoming_value;
                        existing.percent = incoming_pct;
                        existing.level = incoming_level;
                        existing.share_level = incoming_share_level;
                        existing.detail = incoming_detail;
                        existing.stale = stale;
                        existing.switched = switched;
                        existing.at = acc_at;
                        existing.gauges = gauges;
                        existing.details = details;
                    }
                } else {
                    let mut reps = Vec::new();
                    push_unique_name(&mut reps, device_name);
                    let mut confirmed = ExhaustionTracker::default();
                    confirmed.record(&confirm_meta);
                    svc.accounts.insert(
                        fp.clone(),
                        MergedSubAccount {
                            fingerprint: fp,
                            label: incoming_label,
                            value: incoming_value,
                            percent: incoming_pct,
                            level: incoming_level,
                            share_level: incoming_share_level,
                            detail: incoming_detail,
                            stale,
                            switched,
                            at: acc_at,
                            gauges,
                            details,
                            reporters: reps,
                            confirmed,
                        },
                    );
                }
            }
        } else {
            svc.legacy_entries.push((device_id.to_string(), device_name.to_string(), at, obj.clone()));
        }
    }
}

fn finalize_sub_services(
    mut map: HashMap<String, SubServiceMerge>,
    _multi_device_scope: bool,
) -> Vec<(String, MergedService)> {
    let mut ordered = Vec::with_capacity(map.len());
    for service in catalog::SERVICES {
        if let Some(svc) = map.remove(service.key) {
            ordered.push(svc);
        }
    }
    let mut rest: Vec<SubServiceMerge> = map.into_values().collect();
    rest.sort_by(|a, b| a.id.cmp(&b.id));
    ordered.extend(rest);

    ordered
        .into_iter()
        .map(|mut svc| {
            let id = svc.id.clone();
            if svc.accounts.is_empty() {
                svc.legacy_entries.sort_by(|a, b| {
                    b.2.total_cmp(&a.2)
                        .then_with(|| service_richness(&b.3).cmp(&service_richness(&a.3)))
                        .then_with(|| a.1.cmp(&b.1))
                });
                let (at, obj, reps) =
                    if let Some((dev_id, dev, leg_at, mut leg_obj)) = svc.legacy_entries.into_iter().next() {
                        let leg_val = leg_obj.get("value").and_then(Json::as_str).unwrap_or("").to_string();
                        let leg_pct = leg_obj.get("percent").and_then(Json::number);
                        let leg_level = leg_obj.get("level").and_then(Json::as_str).unwrap_or("normal").to_string();
                        let leg_gauges = leg_obj.get("gauges").and_then(Json::as_array).cloned().unwrap_or_default();
                        let mut confirmed = ExhaustionTracker::default();
                        confirmed.record(&SubReadingMeta {
                            value: &leg_val,
                            percent: leg_pct,
                            level: &leg_level,
                            stale: false,
                            switched: false,
                            gauges: &leg_gauges,
                            device_id: &dev_id,
                            device_name: &dev,
                            as_of: leg_at,
                        });
                        if !leg_gauges.is_empty() {
                            leg_obj.insert("gauges", Json::Array(confirmed.annotate_gauges(&leg_gauges, true)));
                        }
                        leg_obj.insert("confirmedBy", confirmed.account_confirmed(true));
                        (leg_at, leg_obj, vec![dev])
                    } else {
                        (
                            svc.latest_at,
                            object! { "id" => id.as_str(), "label" => svc.label.as_str(), "value" => "" },
                            vec![],
                        )
                    };
                return (id, (at, obj, reps));
            }
            let mut accounts: Vec<MergedSubAccount> = svc.accounts.into_values().collect();
            // When mixed with legacy clients (`R14-07`), keep each legacy device's reading as its own per-device entry
            // so it stays viewable without falsely merging into an unknown structured account.
            svc.legacy_entries.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
            for (dev_id, dev, leg_at, leg_obj) in svc.legacy_entries {
                let leg_val = leg_obj.get("value").and_then(Json::as_str).unwrap_or("").to_string();
                let leg_pct = leg_obj.get("percent").and_then(Json::number);
                let leg_level = leg_obj.get("level").and_then(Json::as_str).unwrap_or("normal").to_string();
                let leg_gauges = leg_obj.get("gauges").and_then(Json::as_array).cloned().unwrap_or_default();
                let mut confirmed = ExhaustionTracker::default();
                confirmed.record(&SubReadingMeta {
                    value: &leg_val,
                    percent: leg_pct,
                    level: &leg_level,
                    stale: false,
                    switched: false,
                    gauges: &leg_gauges,
                    device_id: &dev_id,
                    device_name: &dev,
                    as_of: leg_at,
                });
                accounts.push(MergedSubAccount {
                    fingerprint: format!("legacy:{dev}"),
                    label: format!("{dev}（旧版）"),
                    value: leg_val,
                    percent: leg_pct,
                    level: leg_level,
                    share_level: leg_obj.get("shareLevel").and_then(Json::as_str).map(String::from),
                    detail: leg_obj.get("detail").and_then(Json::as_str).map(String::from),
                    stale: false,
                    switched: false,
                    at: leg_at,
                    gauges: leg_gauges,
                    details: leg_obj.get("details").and_then(Json::as_array).cloned().unwrap_or_default(),
                    reporters: vec![dev],
                    confirmed,
                });
            }

            if accounts.len() == 1 {
                let acc = accounts.remove(0);
                let annotated_gauges = acc.annotated_gauges();
                let confirmed_by = acc.confirmed_by();
                let mut obj = object! {
                    "id" => id.as_str(),
                    "label" => svc.label.as_str(),
                    "value" => acc.value,
                    "level" => acc.level,
                    "confirmedBy" => confirmed_by,
                };
                if let Some(p) = acc.percent {
                    obj.insert("percent", p);
                }
                if let Some(sl) = acc.share_level {
                    obj.insert("shareLevel", sl);
                }
                if let Some(d) = acc.detail {
                    obj.insert("detail", d);
                }
                if !annotated_gauges.is_empty() {
                    obj.insert("gauges", Json::Array(annotated_gauges));
                }
                if !acc.details.is_empty() {
                    obj.insert("details", Json::Array(acc.details));
                }
                return (id, (acc.at, obj, acc.reporters));
            }

            // Multiple distinct accounts in three tiers (R15-13): the current ones (live, and read within an hour of the
            // newest live reading: a computer offline since yesterday doesn't make the headline, HUB-ACCT-3), highest
            // usage first; then the ones still signed in whose reading is stale or an hour behind, newest first; then
            // the ones switched away from, newest first. A switched-away account never heads over one still in use.
            let newest_live =
                accounts.iter().filter(|a| !(a.stale || a.switched)).map(|a| a.at).fold(0.0_f64, f64::max);
            let tier = |a: &MergedSubAccount| {
                if a.switched {
                    2
                } else if a.stale || a.at + 3600.0 < newest_live {
                    1
                } else {
                    0
                }
            };
            accounts.sort_by(|a, b| {
                let by_percent = b.percent.unwrap_or(-1.0).total_cmp(&a.percent.unwrap_or(-1.0));
                let by_time = b.at.total_cmp(&a.at);
                tier(a)
                    .cmp(&tier(b))
                    .then(if tier(a) == 0 { by_percent.then(by_time) } else { by_time.then(by_percent) })
                    .then_with(|| a.fingerprint.cmp(&b.fingerprint))
            });

            // Assign clean, disambiguated display labels for every account.
            let mut used_names: HashMap<String, usize> = HashMap::new();
            for (idx, acc) in accounts.iter_mut().enumerate() {
                let base = if !acc.label.is_empty() {
                    acc.label.clone()
                } else if let Some(dev) = acc.reporters.first() {
                    dev.clone()
                } else {
                    format!("账号 {}", idx + 1)
                };
                let seen = used_names.entry(base.clone()).or_insert(0);
                *seen += 1;
                acc.label = if *seen == 1 { base } else { format!("{base} #{}", *seen) };
            }

            let primary = &accounts[0];
            let mut accounts_json = Vec::with_capacity(accounts.len());
            let mut fallback_details = Vec::with_capacity(accounts.len());
            let mut adopted_reporters: Vec<String> = Vec::new();
            for acc in &accounts {
                for rep in &acc.reporters {
                    push_unique_name(&mut adopted_reporters, rep);
                }
                let annotated_gauges = acc.annotated_gauges();
                let mut aj = object! {
                    "fingerprint" => acc.fingerprint.as_str(),
                    "label" => acc.label.as_str(),
                    "value" => acc.value.as_str(),
                    "usageLevel" => acc.level.as_str(),
                    "stale" => acc.stale,
                    "switched" => acc.switched,
                    "asOf" => acc.at,
                    "reportedBy" => Json::Array(acc.reporters.iter().cloned().map(Json::from).collect()),
                    "confirmedBy" => acc.confirmed_by(),
                };
                if let Some(p) = acc.percent {
                    aj.insert("percent", p);
                }
                if let Some(sl) = acc.share_level.as_deref() {
                    aj.insert("shareLevel", sl);
                }
                if let Some(d) = acc.detail.as_deref() {
                    aj.insert("detail", d);
                }
                if !annotated_gauges.is_empty() {
                    aj.insert("gauges", Json::Array(annotated_gauges));
                }
                if !acc.details.is_empty() {
                    aj.insert("details", Json::Array(acc.details.clone()));
                }
                accounts_json.push(Json::Object(aj));

                let mut dr = object! {
                    "label" => acc.label.as_str(),
                    "value" => acc.value.as_str(),
                    "usageLevel" => acc.level.as_str(),
                };
                if !acc.details.is_empty() {
                    dr.insert("children", Json::Array(acc.details.clone()));
                }
                if !acc.reporters.is_empty() {
                    dr.insert("reportedBy", Json::Array(acc.reporters.iter().cloned().map(Json::from).collect()));
                }
                fallback_details.push(Json::Object(dr));
            }

            // The headline's time is its own account's, so an old one says 截至.
            let latest_at = primary.at;
            let primary_gauges = primary.annotated_gauges();
            let mut obj = object! {
                "id" => id.as_str(),
                "label" => svc.label.as_str(),
                "value" => primary.value.as_str(),
                "level" => primary.level.as_str(),
                "accounts" => Json::Array(accounts_json),
                "details" => Json::Array(fallback_details),
                "confirmedBy" => primary.confirmed_by(),
            };
            if let Some(p) = primary.percent {
                obj.insert("percent", p);
            }
            if let Some(sl) = primary.share_level.as_deref() {
                obj.insert("shareLevel", sl);
            }
            if let Some(d) = primary.detail.as_deref() {
                obj.insert("detail", d);
            }
            if !primary_gauges.is_empty() {
                obj.insert("gauges", Json::Array(primary_gauges));
            }
            (id, (latest_at, obj, adopted_reporters))
        })
        .collect()
}

fn normalize_detail_children(raw: Option<&Json>) -> Vec<Json> {
    let Some(arr) = raw.and_then(Json::as_array) else { return Vec::new() };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr.iter().take(24) {
        let Some(obj) = item.as_object() else { continue };
        let Some(label) = obj.get("label").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut row = object! {
            "label" => label,
            "children" => Json::Array(normalize_detail_children(obj.get("children"))),
        };
        if let Some(value) = obj.get("value").and_then(Json::as_str).filter(|s| !s.is_empty()) {
            row.insert("value", value);
        }
        if let Some(detail) = obj.get("detail").and_then(Json::as_str).filter(|s| !s.is_empty()) {
            row.insert("detail", detail);
        }
        if let Some(level) = obj.get("usageLevel").and_then(Json::as_str) {
            row.insert("usageLevel", level);
        }
        if let Some(light) = obj.get("statusLight").and_then(Json::as_str) {
            row.insert("statusLight", light);
        }
        if let Some(reps) = obj.get("reportedBy").and_then(Json::as_array).filter(|a| !a.is_empty()) {
            row.insert("reportedBy", Json::Array(reps.clone()));
        }
        out.push(Json::Object(row));
    }
    out
}

fn hydrate_hub_gauges(raw: &[Json], logo_bytes: &impl Fn(&str) -> Option<&'static [u8]>) -> Vec<Json> {
    let mut out = Vec::with_capacity(raw.len());
    for g in raw.iter().take(8) {
        let Some(obj) = g.as_object() else { continue };
        let Some(label) = obj.get("label").and_then(Json::as_str) else { continue };
        let Some(used) = obj.get("used").and_then(Json::number).filter(|v| v.is_finite()) else { continue };
        let level = obj.get("level").and_then(Json::as_str).unwrap_or("normal");
        let place = obj.get("place").and_then(Json::integer).unwrap_or(out.len() as i64);
        let mut item = object! {
            "label" => label,
            "used" => used.clamp(0.0, 100.0),
            "level" => level,
            "place" => place,
        };
        if let Some(group) = obj.get("group").and_then(Json::as_str).filter(|s| !s.is_empty()) {
            item.insert("group", group);
            let files: &[(&str, bool)] = match group {
                "Gemini" => &[("gemini.svg", false)],
                "Claude 和 GPT" => &[("claude.svg", false), ("openai.svg", true)],
                _ => &[],
            };
            let marks: Vec<Json> = files
                .iter()
                .filter_map(|(file, template)| {
                    logo_bytes(file)
                        .map(|bytes| object! { "image" => base64_encode(bytes), "template" => *template }.into())
                })
                .collect();
            if !marks.is_empty() {
                item.insert("marks", Json::Array(marks));
            }
        }
        if let Some(cb) = obj.get("confirmedBy").and_then(Json::as_array) {
            item.insert("confirmedBy", Json::Array(cb.clone()));
        }
        out.push(Json::Object(item));
    }
    out
}

fn model_accent(model: &str) -> Option<&'static str> {
    let lower = model.to_ascii_lowercase();
    for (needle, accent) in [
        ("claude", "claude"),
        ("gpt", "codex"),
        ("codex", "codex"),
        ("o1", "codex"),
        ("o3", "codex"),
        ("o4", "codex"),
        ("gemini", "gemini"),
        ("deepseek", "deepseek-harness"),
        ("kimi", "kimi-api"),
        ("moonshot", "kimi-api"),
        ("grok", "grok"),
        ("minimax", "minimax"),
        ("qwen", "qoder"),
        ("qoder", "qoder"),
        ("cursor", "cursor"),
    ] {
        if lower.contains(needle) {
            return Some(accent);
        }
    }
    None
}

#[derive(Default)]
struct BuiltSeries {
    dates: Vec<String>,
    times: Option<Vec<f64>>,
    positions: Option<Vec<Json>>,
    partial: Option<i64>,
    unit: String,
    span: String,
    histories: HashMap<String, Vec<Json>>,
}

/// Builds continuous, aligned time buckets (`dates`, optional `bucketTimestamps`, `chartUnit`, `chartSpan`,
/// and per-tool `history` arrays) from merged `hours` or `days` arrays across all devices in scope (`HUB-12`).
fn build_series(merged_tools: &HashMap<String, Object>, range: &str, hourly: bool, now: f64) -> BuiltSeries {
    let zone = jiff::tz::TimeZone::system();
    if hourly {
        let mut buckets: BTreeMap<i64, HashMap<String, f64>> = BTreeMap::new();
        for (source, merged) in merged_tools {
            if let Some(hours) = merged.get("hours").and_then(Json::as_array) {
                for row in hours.iter().filter_map(Json::as_object) {
                    let Some(ts) = row.get("timestamp").and_then(Json::number) else { continue };
                    let hour_key = (ts / 3600.0).floor() as i64 * 3600;
                    let tok = row.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
                    *buckets.entry(hour_key).or_default().entry(source.clone()).or_default() += tok;
                }
            }
        }
        let (start, end) = starmeter_core::range_usage::range_bounds(range, now, &zone);
        let hour = |t: f64| (t / 3600.0).floor() as i64 * 3600;
        // A device may report its local day across the Hub's midnight. Preserve those absolute buckets.
        let last_hour = buckets.keys().next_back().copied().unwrap_or(hour(end)).max(hour(end));
        let first_hour =
            buckets.keys().next().copied().unwrap_or(hour(start)).min(hour(start)).max(last_hour - 47 * 3600);
        let mut keys = Vec::new();
        let mut t = first_hour;
        while t <= last_hour && keys.len() < 48 {
            keys.push(t);
            t += 3600;
        }
        if keys.is_empty() {
            keys.push(hour(end));
        }
        let mut histories: HashMap<String, Vec<Json>> = HashMap::new();
        for source in merged_tools.keys() {
            let series = keys
                .iter()
                .map(|k| {
                    let v = buckets.get(k).and_then(|m| m.get(source)).copied().unwrap_or(0.0);
                    Json::from(v.round() as i64)
                })
                .collect();
            histories.insert(source.clone(), series);
        }
        let mut result = BuiltSeries { unit: "每小时".into(), histories, ..Default::default() };
        let mut times = keys.iter().map(|&k| k as f64).collect::<Vec<_>>();
        if range == "today"
            && let Some(index) = keys.iter().position(|k| buckets.get(k).is_some_and(|m| m.values().any(|&v| v > 0.0)))
        {
            // Device-local days can begin before midnight in the Hub's own zone.
            let start = if keys[index] < hour(start) { keys[index] as f64 } else { start };
            let first = merged_tools
                .values()
                .filter_map(|m| m.get("firstActivityAt")?.number())
                .filter(|&t| t >= start && t <= end)
                .reduce(f64::min);
            let chart = dashboard::today_chart(&keys, index, first, start, end);
            for history in result.histories.values_mut() {
                *history = chart.history(history);
            }
            times = chart.times;
            result.positions = Some(chart.positions);
            result.partial = chart.partial;
        }
        if result.positions.is_none() && times.len() > 1 {
            if keys[0] == hour(start) {
                times[0] = start;
            }
            if keys.last() == Some(&hour(end)) {
                *times.last_mut().expect("time slots") = end;
            }
        }
        result.dates = times.iter().map(|&t| dashboard::format(t, &zone, "%H:%M")).collect();
        if range == "yesterday" && keys.last() == Some(&hour(end)) {
            *result.dates.last_mut().expect("time slots") = "24:00".into();
        }
        result.span = format!("{}–{}", result.dates[0], result.dates.last().expect("time slots"));
        result.times = Some(times);
        result
    } else {
        let mut buckets: BTreeMap<String, HashMap<String, f64>> = BTreeMap::new();
        for (source, merged) in merged_tools {
            if let Some(days) = merged.get("days").and_then(Json::as_array) {
                for row in days.iter().filter_map(Json::as_object) {
                    let Some(day) = row.get("date").and_then(Json::as_str) else { continue };
                    if !day.is_ascii() || day.len() < 10 {
                        continue;
                    }
                    let tok = row.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
                    *buckets.entry(day[..10].to_string()).or_default().entry(source.clone()).or_default() += tok;
                }
            }
        }
        let (start, end) = starmeter_core::range_usage::range_bounds(range, now, &zone);
        let mut last = dashboard::day_number(end, &zone);
        let mut first = if range == "all" { last } else { dashboard::day_number(start, &zone) };
        let recorded = buckets
            .into_iter()
            .filter_map(|(date, tools)| Some((dashboard::day_from_iso(&date)?, tools)))
            .collect::<Vec<_>>();
        for (day, _) in &recorded {
            first = first.min(*day);
            last = last.max(*day);
        }
        let days = (last - first + 1) as usize;
        let step = dashboard::chart_day_step(days);
        let count = days.div_ceil(step);
        let dates = (0..days).step_by(step).map(|i| dashboard::iso(first + i as i64)[5..].replace('-', "/")).collect();
        let mut histories: HashMap<_, _> =
            merged_tools.keys().map(|k| (k.clone(), vec![Json::Int(0); count])).collect();
        for (day, tools) in recorded {
            let index = (day - first) as usize / step;
            for (name, value) in tools {
                if let Some(history) = histories.get_mut(&name) {
                    history[index] =
                        Json::Int(history[index].integer().unwrap_or(0).saturating_add(value.round() as i64));
                }
            }
        }
        let span = format!("{}–{}", dashboard::iso(first), dashboard::iso(last));
        let unit = if step == 1 { "每天".into() } else { format!("每 {step} 天") };
        BuiltSeries { dates, span, unit, histories, ..Default::default() }
    }
}

#[cfg(test)]
mod chart_tests {
    use super::*;

    #[test]
    fn a_recent_report_drops_full_hours_outside_the_rolling_window() {
        let usage = object! { "ranges" => object! { "24h" => object! {
            "start" => 36_200,
            "sources" => object! { "claude" => object! {
                "summary" => object! { "totalTokens" => 70, "requests" => 3 },
                "hours" => Json::Array(vec![
                    object! { "timestamp" => 36_000, "totalTokens" => 10, "requests" => 1 }.into(),
                    object! { "timestamp" => 39_600, "totalTokens" => 60, "requests" => 2 }.into(),
                ]),
            } },
        } } };
        let (entry, fresh) = pick_range(&usage, "24h", 36_200.0 + 86_400.0, 39_600.0 + 86_400.0);
        assert!(fresh);
        let entry = entry.unwrap();
        let tool = entry.get("sources").unwrap().get("claude").unwrap();
        assert_eq!(tool.get("summary").unwrap().get("totalTokens"), Some(&Json::Int(60)));
        assert_eq!(tool.get("hours").unwrap().as_array().unwrap().len(), 1);
    }

    #[test]
    fn today_uses_homepage_positions_and_counts_multi_tool_buckets_once() {
        let zone = jiff::tz::TimeZone::system();
        let (start, _) = starmeter_core::range_usage::range_bounds("today", 1_800_007_200.0, &zone);
        let hour = ((start + 8.0 * 3600.0) / 3600.0).floor() as i64 * 3600;
        let now = (hour + 3600 + 900) as f64;
        let source = |tokens, first| {
            object! {
                "firstActivityAt" => hour + first,
                "hours" => Json::Array(vec![
                    object! { "timestamp" => hour, "totalTokens" => tokens }.into(),
                    object! { "timestamp" => hour+3600, "totalTokens" => 12 }.into()
                ])
            }
        };
        let sources = HashMap::from([("claude".into(), source(30i64, 540i64)), ("codex".into(), source(20, 120))]);
        let chart = build_series(&sources, "today", true, now);
        let positions = chart.positions.unwrap();
        assert_eq!(chart.partial, Some(900));
        assert_eq!(chart.times.as_ref().unwrap()[1], (hour + 120) as f64);
        assert_eq!(chart.times.unwrap().last(), Some(&now));
        assert_eq!(positions.first().and_then(Json::number), Some(0.0));
        assert_eq!(positions.last().and_then(Json::number), Some(1.0));
        assert_eq!(chart.histories["claude"], vec![Json::Int(0), Json::Int(0), Json::Int(30), Json::Int(12)]);
        assert_eq!(chart.histories["codex"], vec![Json::Int(0), Json::Int(0), Json::Int(20), Json::Int(12)]);
    }

    #[test]
    fn cache_hit_rate_uses_cache_eligible_inputs_without_double_counting() {
        let dir = std::env::temp_dir().join(format!("starmeter-hub-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = HubStore::open(&dir).unwrap();
        let zone = jiff::tz::TimeZone::system();
        let now = 1_800_050_000.0;
        let (today_start, _) = starmeter_core::range_usage::range_bounds("today", now, &zone);
        let today_day = starmeter_core::tally::local_day(now, &zone);

        let upload = |dev_id: &str, name: &str, sources: Object| {
            store
                .upsert_usage(
                    &UsageInput {
                        device_id: dev_id.into(),
                        name: name.into(),
                        os: "macos".into(),
                        arch: "arm64".into(),
                        version: "6.0.39".into(),
                        usage_payload: object! {
                            "schema" => 1,
                            "device" => dev_id,
                            "name" => name,
                            "updatedAt" => now,
                            "ranges" => object! {
                                "today" => object! {
                                    "start" => today_start,
                                    "end" => now,
                                    "day" => today_day.as_str(),
                                    "sources" => sources,
                                }
                            }
                        },
                        balances: None,
                        subscriptions: None,
                    },
                    now,
                )
                .unwrap();
        };

        // Device A: 270/300 (90%) on claude, 0/100 (0%) on codex, missing cache inputs on qoder.
        upload(
            "dev-a",
            "Mac A",
            object! {
                "claude" => object! {
                    "summary" => object! {
                        "totalTokens" => 400,
                        "inputTokens" => 300,
                        "cacheEligibleInputTokens" => 300,
                        "cacheReadInputTokens" => 270,
                        "outputTokens" => 100,
                        "requests" => 3,
                        "estimatedCostUsd" => 1.0,
                    },
                    "models" => Json::Array(vec![
                        object! {
                            "model" => "claude-sonnet-4-5",
                            "totalTokens" => 400,
                            "inputTokens" => 300,
                            "cacheEligibleInputTokens" => 300,
                            "cacheReadInputTokens" => 270,
                            "outputTokens" => 100,
                            "requests" => 3,
                            "estimatedCostUsd" => 1.0,
                        }.into()
                    ])
                },
                "codex" => object! {
                    "summary" => object! {
                        "totalTokens" => 120,
                        "inputTokens" => 100,
                        "cacheEligibleInputTokens" => 100,
                        "cachedInputTokens" => 0,
                        "outputTokens" => 20,
                        "requests" => 1,
                        "estimatedCostUsd" => 0.2,
                        "credits" => 0,
                    },
                    "models" => Json::Array(vec![
                        object! {
                            "model" => "gpt-5",
                            "totalTokens" => 120,
                            "inputTokens" => 100,
                            "cacheEligibleInputTokens" => 100,
                            "cachedInputTokens" => 0,
                            "outputTokens" => 20,
                            "requests" => 1,
                            "estimatedCostUsd" => 0.2,
                        }.into()
                    ])
                },
                "qoder" => object! {
                    "summary" => object! {
                        "totalTokens" => 0,
                        "requests" => 2,
                        "credits" => 5.0,
                    }
                }
            },
        );

        // Device B: 90/100 (90%) on claude.
        upload(
            "dev-b",
            "Mac B",
            object! {
                "claude" => object! {
                    "summary" => object! {
                        "totalTokens" => 110,
                        "inputTokens" => 100,
                        "cacheEligibleInputTokens" => 100,
                        "cacheReadInputTokens" => 90,
                        "outputTokens" => 10,
                        "requests" => 1,
                        "estimatedCostUsd" => 0.3,
                    },
                    "models" => Json::Array(vec![
                        object! {
                            "model" => "claude-sonnet-4-5-20250929",
                            "totalTokens" => 110,
                            "inputTokens" => 100,
                            "cacheEligibleInputTokens" => 100,
                            "cacheReadInputTokens" => 90,
                            "outputTokens" => 10,
                            "requests" => 1,
                            "estimatedCostUsd" => 0.3,
                        }.into()
                    ])
                }
            },
        );

        // Combined tool snapshot: claude = (270+90)/(300+100) = 0.9, codex = 0/100 = 0.0, qoder = null.
        let snap_all = store.snapshot("today", "tool", None, now, None, |_| None).unwrap();
        let providers = snap_all.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap();
        fn find<'a>(list: &'a [Json], id: &str) -> &'a Json {
            list.iter().find(|p| p.get("id").and_then(Json::as_str) == Some(id)).unwrap()
        }
        let claude = find(providers, "claude");
        assert!((claude.get("cache").and_then(Json::number).unwrap() - 0.9).abs() < 1e-6);
        assert_eq!(claude.get("cacheInputs").and_then(Json::number), Some(400.0));
        let codex = find(providers, "codex");
        assert_eq!(codex.get("cache").and_then(Json::number), Some(0.0));
        // An upload's 0 Credits is no Credits on the card, as on the panel; Qoder's 5 stay.
        assert!(codex.get("credits").is_none_or(Json::is_null));
        assert_eq!(codex.get("cacheInputs").and_then(Json::number), Some(100.0));
        let qoder = find(providers, "qoder");
        assert!(qoder.get("cache").is_none_or(Json::is_null));

        // Combined model snapshot: claude-sonnet-4-5 = 0.9, gpt-5 = 0.0.
        let snap_model = store.snapshot("today", "model", None, now, None, |_| None).unwrap();
        let cards = snap_model.get("dashboard").and_then(|d| d.get("cards")).and_then(Json::as_array).unwrap();
        let m_claude = find(cards, "model:claude-sonnet-4-5");
        assert!((m_claude.get("cache").and_then(Json::number).unwrap() - 0.9).abs() < 1e-6);
        assert_eq!(m_claude.get("cacheInputs").and_then(Json::number), Some(400.0));
        // Device B writes the model with its date: still one card, by the panel's name (UX-8).
        assert_eq!(m_claude.get("name").and_then(Json::as_str), Some("Claude Sonnet 4.5"));
        assert_eq!(m_claude.get("tokens").and_then(Json::number), Some(510.0));
        assert!(cards.iter().all(|c| c.get("id").and_then(Json::as_str) != Some("model:claude-sonnet-4-5-20250929")));
        let claude_models = find(providers, "claude").get("models").and_then(Json::as_array).unwrap();
        assert_eq!(claude_models.len(), 1, "one row for the model on the tool's card");
        assert_eq!(claude_models[0].get("name").and_then(Json::as_str), Some("claude-sonnet-4-5"));
        let m_gpt = find(cards, "model:gpt-5");
        assert_eq!(m_gpt.get("cache").and_then(Json::number), Some(0.0));
        assert_eq!(m_gpt.get("cacheInputs").and_then(Json::number), Some(100.0));

        // Single-device snapshot: dev-b claude = 90/100 = 0.9.
        let snap_b = store.snapshot("today", "tool", Some("dev-b"), now, None, |_| None).unwrap();
        let prov_b = snap_b.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap();
        let claude_b = find(prov_b, "claude");
        assert!((claude_b.get("cache").and_then(Json::number).unwrap() - 0.9).abs() < 1e-6);
        assert_eq!(claude_b.get("cacheInputs").and_then(Json::number), Some(100.0));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_hit_rate_distinguishes_unmeasured_inputs_and_merges_mixed_aliases() {
        let dir = std::env::temp_dir().join(format!("starmeter-hub-cache-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = HubStore::open(&dir.join("hub.db")).unwrap();
        let now = 1_800_050_000.0;
        let zone = jiff::tz::TimeZone::system();
        let (today_start, _) = starmeter_core::range_usage::range_bounds("today", now, &zone);
        let today_day = starmeter_core::tally::local_day(today_start, &zone);

        let upload = |id: &str, name: &str, sources: Object| {
            store
                .upsert_usage(
                    &UsageInput {
                        device_id: id.into(),
                        name: name.into(),
                        os: "macos".into(),
                        arch: "arm64".into(),
                        version: "6.0.39".into(),
                        usage_payload: object! {
                            "schema" => 1,
                            "device" => id,
                            "name" => name,
                            "ranges" => object! {
                                "today" => object! {
                                    "day" => today_day.as_str(),
                                    "start" => today_start,
                                    "end" => now,
                                    "sources" => sources,
                                }
                            }
                        },
                        balances: None,
                        subscriptions: None,
                    },
                    now,
                )
                .unwrap();
        };

        fn find<'a>(list: &'a [Json], id: &str) -> &'a Json {
            list.iter().find(|p| p.get("id").and_then(Json::as_str) == Some(id)).unwrap()
        }

        // HUB-CACHE-INPUT-1 (reopened): device reports inputTokens=100 while omitting all cache-read fields.
        upload(
            "dev-unmeasured",
            "Unmeasured Node",
            object! {
                "claude" => object! {
                    "summary" => object! {
                        "totalTokens" => 120,
                        "inputTokens" => 100,
                        "outputTokens" => 20,
                        "requests" => 1,
                        "estimatedCostUsd" => 0.1,
                    },
                    "models" => Json::Array(vec![
                        object! {
                            "model" => "claude-sonnet-4-5",
                            "totalTokens" => 120,
                            "inputTokens" => 100,
                            "outputTokens" => 20,
                            "requests" => 1,
                            "estimatedCostUsd" => 0.1,
                        }.into()
                    ])
                }
            },
        );
        let snap_unm_tool = store.snapshot("today", "tool", Some("dev-unmeasured"), now, None, |_| None).unwrap();
        let unm_claude = find(
            snap_unm_tool.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap(),
            "claude",
        );
        assert!(unm_claude.get("cache").is_none_or(Json::is_null), "omitted cache-read must stay unknown");
        assert_eq!(unm_claude.get("cacheInputs").and_then(Json::number), Some(0.0));
        let snap_unm_model = store.snapshot("today", "model", Some("dev-unmeasured"), now, None, |_| None).unwrap();
        let unm_model = find(
            snap_unm_model.get("dashboard").and_then(|d| d.get("cards")).and_then(Json::as_array).unwrap(),
            "model:claude-sonnet-4-5",
        );
        assert!(unm_model.get("cache").is_none_or(Json::is_null), "omitted model cache-read must stay unknown");
        assert_eq!(unm_model.get("cacheInputs").and_then(Json::number), Some(0.0));

        // HUB-CACHE-MERGE-1: Dev A uses cacheReadInputTokens=90 + cacheEligibleInputTokens=100 (plus duplicate alias),
        // Dev B uses cachedInputTokens=10 + inputTokens=100. Together with dev-unmeasured (which has no cache-read field
        // and must NOT dilute), combined claude & claude-sonnet-4-5 must both be 100/200 = 0.5 with cacheInputs = 200.
        upload(
            "dev-a",
            "Node A",
            object! {
                "claude" => object! {
                    "summary" => object! {
                        "totalTokens" => 110,
                        "inputTokens" => 100,
                        "cacheEligibleInputTokens" => 100,
                        "cacheReadInputTokens" => 90,
                        "cachedInputTokens" => 90,
                        "outputTokens" => 10,
                        "requests" => 1,
                        "estimatedCostUsd" => 0.2,
                    },
                    "models" => Json::Array(vec![
                        object! {
                            "model" => "claude-sonnet-4-5",
                            "totalTokens" => 110,
                            "inputTokens" => 100,
                            "cacheEligibleInputTokens" => 100,
                            "cacheReadInputTokens" => 90,
                            "cachedInputTokens" => 90,
                            "outputTokens" => 10,
                            "requests" => 1,
                            "estimatedCostUsd" => 0.2,
                        }.into()
                    ])
                }
            },
        );
        upload(
            "dev-b",
            "Node B",
            object! {
                "claude" => object! {
                    "summary" => object! {
                        "totalTokens" => 110,
                        "inputTokens" => 100,
                        "cachedInputTokens" => 10,
                        "outputTokens" => 10,
                        "requests" => 1,
                        "estimatedCostUsd" => 0.2,
                    },
                    "models" => Json::Array(vec![
                        object! {
                            "model" => "claude-sonnet-4-5",
                            "totalTokens" => 110,
                            "inputTokens" => 100,
                            "cachedInputTokens" => 10,
                            "outputTokens" => 10,
                            "requests" => 1,
                            "estimatedCostUsd" => 0.2,
                        }.into()
                    ])
                }
            },
        );

        // Single-device checks: Dev A = 90/100 (duplicate alias not double-counted), Dev B = 10/100.
        let snap_a = store.snapshot("today", "tool", Some("dev-a"), now, None, |_| None).unwrap();
        let claude_a =
            find(snap_a.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap(), "claude");
        assert!((claude_a.get("cache").and_then(Json::number).unwrap() - 0.9).abs() < 1e-6);
        assert_eq!(claude_a.get("cacheInputs").and_then(Json::number), Some(100.0));

        let snap_b = store.snapshot("today", "tool", Some("dev-b"), now, None, |_| None).unwrap();
        let claude_b =
            find(snap_b.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap(), "claude");
        assert!((claude_b.get("cache").and_then(Json::number).unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(claude_b.get("cacheInputs").and_then(Json::number), Some(100.0));

        // Combined across all 3 devices: (90 + 10) / (100 + 100) = 0.5, weight 200 (dev-unmeasured excluded from denominator).
        let snap_all = store.snapshot("today", "tool", None, now, None, |_| None).unwrap();
        let claude_all = find(
            snap_all.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap(),
            "claude",
        );
        assert!((claude_all.get("cache").and_then(Json::number).unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(claude_all.get("cacheInputs").and_then(Json::number), Some(200.0));

        let snap_model_all = store.snapshot("today", "model", None, now, None, |_| None).unwrap();
        let model_all = find(
            snap_model_all.get("dashboard").and_then(|d| d.get("cards")).and_then(Json::as_array).unwrap(),
            "model:claude-sonnet-4-5",
        );
        assert!((model_all.get("cache").and_then(Json::number).unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(model_all.get("cacheInputs").and_then(Json::number), Some(200.0));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_time_includes_silent_days_and_keeps_totals_in_at_most_sixty_buckets() {
        let now = 1_800_007_200.0;
        let day = dashboard::day_number(now, &jiff::tz::TimeZone::system());
        let tools = HashMap::from([(
            "claude".into(),
            object! {
                "days" => Json::Array(vec![
                    object! {"date" => dashboard::iso(day-120), "totalTokens" => 7}.into(),
                    object! {"date" => dashboard::iso(day), "totalTokens" => 4}.into(),
                ])
            },
        )]);
        let result = build_series(&tools, "all", false, now);
        assert_eq!(result.dates.len(), 41);
        assert_eq!(result.unit, "每 3 天");
        let values = &result.histories["claude"];
        assert_eq!(values.iter().filter_map(Json::integer).sum::<i64>(), 11);
        assert!(values[1..40].iter().all(|v| v.integer() == Some(0)));
    }

    #[test]
    fn multi_device_merges_api_keys_by_fingerprint_and_preserves_distinct_subscription_accounts() {
        let now = 1_800_010_000.0;
        // API merge: Mac reports key-A (¥100) + key-B (¥50); Linux reports key-B (¥55 newer) + key-C (¥200).
        // Expected deduplicated union: key-A (¥100, Mac) + key-B (¥55, Mac+Linux) + key-C (¥200, Linux) = ¥355.00 (3).
        let mut api_map: HashMap<String, ApiServiceMerge> = HashMap::new();
        let mac_bal = vec![Json::Object(object! {
            "id" => "deepseek",
            "label" => "DeepSeek API",
            "value" => "余额 ¥150.00 (2)",
            "keys" => Json::Array(vec![
                object! { "fingerprint" => "key:aaaa11112222", "label" => "个人", "kind" => "balance", "amount" => 100.0, "currency" => "CNY", "value" => "余额 ¥100.00", "asOf" => now - 60.0 }.into(),
                object! { "fingerprint" => "key:bbbb11112222", "label" => "共用", "kind" => "balance", "amount" => 50.0, "currency" => "CNY", "value" => "余额 ¥50.00", "asOf" => now - 60.0 }.into(),
            ]),
        })];
        let linux_bal = vec![Json::Object(object! {
            "id" => "deepseek",
            "label" => "DeepSeek API",
            "value" => "余额 ¥255.00 (2)",
            "keys" => Json::Array(vec![
                object! { "fingerprint" => "key:bbbb11112222", "label" => "共用", "kind" => "balance", "amount" => 55.0, "currency" => "CNY", "value" => "余额 ¥55.00", "asOf" => now - 10.0 }.into(),
                object! { "fingerprint" => "key:cccc11112222", "label" => "公司", "kind" => "balance", "amount" => 200.0, "currency" => "CNY", "value" => "余额 ¥200.00", "asOf" => now - 10.0 }.into(),
            ]),
        })];
        merge_api_items(&mut api_map, &mac_bal, now - 60.0, "MacBook");
        merge_api_items(&mut api_map, &linux_bal, now - 10.0, "Linux Box");
        let finalized_api = finalize_api_services(api_map);
        assert_eq!(finalized_api.len(), 1);
        let (_, (_, ds_obj, ds_reps)) = &finalized_api[0];
        assert_eq!(ds_obj.get("value").and_then(Json::as_str), Some("余额 ¥355.00 (3)"));
        assert_eq!(ds_reps, &vec!["MacBook".to_string(), "Linux Box".to_string()]);
        let merged_keys = ds_obj.get("keys").and_then(Json::as_array).unwrap();
        assert_eq!(merged_keys.len(), 3);
        let shared = merged_keys
            .iter()
            .find(|k| k.get("fingerprint").and_then(Json::as_str) == Some("key:bbbb11112222"))
            .unwrap();
        assert_eq!(shared.get("amount").and_then(Json::number), Some(55.0));
        assert_eq!(shared.get("reportedBy").and_then(Json::as_array).unwrap().len(), 2);

        // Subscription merge:
        // 1) Claude has TWO distinct accounts (Mac = 个人 83%, Linux = 公司 24%) -> both preserved in accounts[]!
        // 2) ChatGPT has SAME account on both Mac & Linux -> collapsed into 1 flat entry (no multi-account array)!
        let mut sub_map: HashMap<String, SubServiceMerge> = HashMap::new();
        let mac_sub = vec![
            Json::Object(object! {
                "id" => "claude-subscription",
                "label" => "Claude 订阅",
                "value" => "本周已用 83%",
                "accounts" => Json::Array(vec![
                    object! { "fingerprint" => "acct:111111111111", "label" => "个人", "value" => "本周已用 83%", "percent" => 83.0, "level" => "warning", "asOf" => now - 30.0 }.into(),
                ]),
            }),
            Json::Object(object! {
                "id" => "chatgpt",
                "label" => "ChatGPT 订阅",
                "value" => "本周已用 40%",
                "accounts" => Json::Array(vec![
                    object! { "fingerprint" => "acct:999999999999", "label" => "", "value" => "本周已用 40%", "percent" => 40.0, "level" => "normal", "asOf" => now - 40.0 }.into(),
                ]),
            }),
        ];
        let linux_sub = vec![
            Json::Object(object! {
                "id" => "claude-subscription",
                "label" => "Claude 订阅",
                "value" => "本周已用 24%",
                "accounts" => Json::Array(vec![
                    object! { "fingerprint" => "acct:222222222222", "label" => "公司", "value" => "本周已用 24%", "percent" => 24.0, "level" => "normal", "asOf" => now - 10.0 }.into(),
                ]),
            }),
            Json::Object(object! {
                "id" => "chatgpt",
                "label" => "ChatGPT 订阅",
                "value" => "本周已用 45%",
                "accounts" => Json::Array(vec![
                    object! { "fingerprint" => "acct:999999999999", "label" => "", "value" => "本周已用 45%", "percent" => 45.0, "level" => "normal", "asOf" => now - 5.0 }.into(),
                ]),
            }),
        ];
        merge_sub_items(&mut sub_map, &mac_sub, now - 30.0, "dev-mac", "MacBook");
        merge_sub_items(&mut sub_map, &linux_sub, now - 5.0, "dev-linux", "Linux Box");
        let finalized_sub = finalize_sub_services(sub_map, true);
        let (_, (_, gpt, gpt_reps)) = finalized_sub.iter().find(|(id, _)| id == "chatgpt").unwrap();
        assert_eq!(gpt.get("value").and_then(Json::as_str), Some("本周已用 45%"));
        assert!(gpt.get("accounts").is_none());
        assert_eq!(gpt_reps.len(), 2);

        let (_, (_, claude, _)) = finalized_sub.iter().find(|(id, _)| id == "claude-subscription").unwrap();
        assert_eq!(claude.get("value").and_then(Json::as_str), Some("本周已用 83%"));
        let claude_accts = claude.get("accounts").and_then(Json::as_array).unwrap();
        assert_eq!(claude_accts.len(), 2);
        assert_eq!(claude_accts[0].get("label").and_then(Json::as_str), Some("个人"));
        assert_eq!(claude_accts[1].get("label").and_then(Json::as_str), Some("公司"));

        // R14-07 & R14-10: Mixed new + legacy clients keep legacy readable without blind summing,
        // match top-level timestamp & reporters to adopted headline, and keep stale != switched.
        for reverse in [false, true] {
            let mut mixed_api: HashMap<String, ApiServiceMerge> = HashMap::new();
            let new_api = vec![Json::Object(object! {
                "id" => "deepseek", "label" => "DeepSeek API", "value" => "余额 ¥55.00",
                "keys" => Json::Array(vec![
                    object! { "fingerprint" => "key:new000000001", "label" => "默认", "kind" => "balance", "amount" => 55.0, "currency" => "CNY", "value" => "余额 ¥55.00", "failed" => false, "asOf" => 100.0 }.into(),
                ]),
            })];
            let legacy_api = vec![Json::Object(object! {
                "id" => "deepseek", "label" => "DeepSeek API", "value" => "余额 ¥150.00",
            })];
            if reverse {
                merge_api_items(&mut mixed_api, &legacy_api, 200.0, "OldMac");
                merge_api_items(&mut mixed_api, &new_api, 100.0, "NewMac");
            } else {
                merge_api_items(&mut mixed_api, &new_api, 100.0, "NewMac");
                merge_api_items(&mut mixed_api, &legacy_api, 200.0, "OldMac");
            }
            let fin_api = finalize_api_services(mixed_api);
            let (_, (api_at, api_obj, api_reps)) = fin_api.iter().find(|(id, _)| id == "deepseek").unwrap();
            assert_eq!(api_obj.get("value").and_then(Json::as_str), Some("余额 ¥55.00"), "never blind-sum legacy");
            assert_eq!(*api_at, 100.0, "top-level timestamp matches adopted headline");
            assert_eq!(api_reps, &vec!["NewMac".to_string()], "top-level reporters match adopted headline");
            let det = api_obj.get("details").and_then(Json::as_array).unwrap();
            assert_eq!(det.len(), 2, "legacy device reading preserved per device in details");
            assert_eq!(det[1].get("value").and_then(Json::as_str), Some("余额 ¥150.00"));

            let mut mixed_sub: HashMap<String, SubServiceMerge> = HashMap::new();
            let new_sub = vec![Json::Object(object! {
                "id" => "claude-subscription", "label" => "Claude 订阅", "value" => "本周已用 20%",
                "accounts" => Json::Array(vec![
                    object! { "fingerprint" => "acct:new000000001", "label" => "工作", "value" => "本周已用 20%", "percent" => 20.0, "level" => "normal", "stale" => true, "switched" => false, "asOf" => 100.0 }.into(),
                ]),
            })];
            let legacy_sub = vec![Json::Object(object! {
                "id" => "claude-subscription", "label" => "Claude 订阅", "value" => "本周已用 90%", "percent" => 90.0, "level" => "danger",
            })];
            if reverse {
                merge_sub_items(&mut mixed_sub, &legacy_sub, 200.0, "dev-old", "OldMac");
                merge_sub_items(&mut mixed_sub, &new_sub, 100.0, "dev-new", "NewMac");
            } else {
                merge_sub_items(&mut mixed_sub, &new_sub, 100.0, "dev-new", "NewMac");
                merge_sub_items(&mut mixed_sub, &legacy_sub, 200.0, "dev-old", "OldMac");
            }
            let fin_sub = finalize_sub_services(mixed_sub, true);
            let (_, (sub_at, sub_obj, sub_reps)) = fin_sub.iter().find(|(id, _)| id == "claude-subscription").unwrap();
            assert_eq!(*sub_at, 200.0);
            assert_eq!(sub_reps.len(), 2);
            let accts = sub_obj.get("accounts").and_then(Json::as_array).unwrap();
            assert_eq!(accts.len(), 2, "both new and legacy subscription readings preserved");
            assert_eq!(accts[0].get("value").and_then(Json::as_str), Some("本周已用 90%"));
            assert_eq!(accts[1].get("stale").and_then(Json::as_bool), Some(true));
            assert_eq!(accts[1].get("switched").and_then(Json::as_bool), Some(false), "R14-10: stale != switched");
        }
    }

    #[test]
    fn shared_subscription_tracks_per_window_exhaustion_confirmers_separately_from_all_reporters() {
        let dir = std::env::temp_dir().join(format!(
            "starmeter-hub-shared-confirm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = HubStore::open(&dir).unwrap();
        let now = 1_800_050_000.0;

        let upload = |dev_id: &str, name: &str, week_used: f64, five_h_used: f64, as_of: f64| {
            let level = if week_used >= 100.0 { "critical" } else { "normal" };
            let five_h_level = if five_h_used >= 100.0 { "critical" } else { "normal" };
            store
                .upsert_usage(
                    &UsageInput {
                        device_id: dev_id.into(),
                        name: name.into(),
                        os: "macos".into(),
                        arch: "aarch64".into(),
                        version: "6.0.47".into(),
                        usage_payload: object! { "ranges" => object! {} },
                        balances: None,
                        subscriptions: Some(vec![
                            object! {
                                "id" => "claude-subscription",
                                "label" => "Claude 订阅",
                                "value" => format!("本周已用 {}%", week_used as i64),
                                "accounts" => Json::Array(vec![
                                    object! {
                                        "fingerprint" => "acct:shared-claude",
                                        "label" => "Shared",
                                        "value" => format!("本周已用 {}%", week_used as i64),
                                        "percent" => week_used,
                                        "level" => level,
                                        "asOf" => as_of,
                                        "gauges" => Json::Array(vec![
                                            object! { "label" => "5 小时", "used" => five_h_used, "level" => five_h_level, "place" => 0 }.into(),
                                            object! { "label" => "本周", "used" => week_used, "level" => level, "place" => 1 }.into(),
                                        ]),
                                    }.into(),
                                ]),
                            }
                            .into(),
                        ]),
                    },
                    as_of,
                )
                .unwrap();
        };

        // 1) B reports shared Claude 60% (5h=100% critical), A later reports 100% weekly (5h=30% normal).
        upload("dev-b", "Device B", 60.0, 100.0, now - 60.0);
        upload("dev-a", "Device A", 100.0, 30.0, now - 10.0);
        let overlay = HashMap::from([
            ("dev-a".to_string(), (false, now - 400.0, 0, 0.0)),
            ("dev-b".to_string(), (true, now, 0, 0.0)),
        ]);
        let snap = store.snapshot("today", "tool", None, now, Some(&overlay), |_| None).unwrap();
        let entries = snap.get("entries").and_then(Json::as_array).unwrap();
        let claude =
            entries.iter().find(|e| e.get("module").and_then(Json::as_str) == Some("claude-subscription")).unwrap();
        // Details keep full reportedBy list [Device B, Device A] and winning reading's asOf (A's timestamp).
        let reps: Vec<&str> =
            claude.get("reportedBy").and_then(Json::as_array).unwrap().iter().filter_map(Json::as_str).collect();
        assert_eq!(reps.len(), 2);
        assert!(reps.contains(&"Device A") && reps.contains(&"Device B"));
        assert_eq!(claude.get("asOf").and_then(Json::number), Some(now - 10.0));
        // Only Device A confirmed weekly 100%; Device B is NOT in confirmedBy!
        let gauges = claude.get("gauges").and_then(Json::as_array).unwrap();
        let week_g = gauges.iter().find(|g| g.get("label").and_then(Json::as_str) == Some("本周")).unwrap();
        let week_cb = week_g.get("confirmedBy").and_then(Json::as_array).unwrap();
        assert_eq!(week_cb.len(), 1);
        assert_eq!(week_cb[0].get("id").and_then(Json::as_str), Some("dev-a"));
        assert_eq!(week_cb[0].get("asOf").and_then(Json::number), Some(now - 10.0));
        let top_cb = claude.get("confirmedBy").and_then(Json::as_array).unwrap();
        assert_eq!(top_cb.len(), 1);
        assert_eq!(top_cb[0].get("id").and_then(Json::as_str), Some("dev-a"));

        // 2) Device B also confirms 100% weekly -> both A and B appear in confirmedBy with their own timestamps!
        upload("dev-b", "Device B", 100.0, 40.0, now - 5.0);
        let snap2 = store.snapshot("today", "tool", None, now, Some(&overlay), |_| None).unwrap();
        let claude2 = snap2
            .get("entries")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|e| e.get("module").and_then(Json::as_str) == Some("claude-subscription"))
            .unwrap();
        let week_cb2 = claude2
            .get("gauges")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|g| g.get("label").and_then(Json::as_str) == Some("本周"))
            .unwrap()
            .get("confirmedBy")
            .and_then(Json::as_array)
            .unwrap();
        let ids2: Vec<&str> = week_cb2.iter().filter_map(|c| c.get("id").and_then(Json::as_str)).collect();
        assert_eq!(ids2.len(), 2);
        assert!(ids2.contains(&"dev-a") && ids2.contains(&"dev-b"));

        // 3) Device B later drops back to 60% (newer than A's 100%) -> winning reading is 60% (not exhausted).
        upload("dev-b", "Device B", 60.0, 20.0, now - 1.0);
        let snap3 = store.snapshot("today", "tool", None, now, Some(&overlay), |_| None).unwrap();
        let claude3 = snap3
            .get("entries")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|e| e.get("module").and_then(Json::as_str) == Some("claude-subscription"))
            .unwrap();
        assert_eq!(claude3.get("value").and_then(Json::as_str), Some("本周已用 60%"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;

    pub(super) fn open(tag: &str) -> (HubStore, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("starmeter-hub-device-{tag}-{}", starmeter_core::runtime::random_hex(6)));
        let _ = std::fs::remove_dir_all(&dir);
        (HubStore::open(&dir).unwrap(), dir)
    }

    /// One computer's upload received at `at`: its whole history by day, per tool, and nothing for today.
    pub(super) fn upload(store: &HubStore, id: &str, name: &str, os: &str, at: f64, days: &[(&str, &str, f64)]) {
        let mut sources = Object::new();
        for (source, date, tokens) in days {
            if !sources.contains_key(source) {
                sources.insert(
                    *source,
                    object! {
                        "summary" => object! { "totalTokens" => 0.0, "requests" => 0.0 },
                        "days" => Json::Array(vec![]),
                    },
                );
            }
            let Some(Json::Object(obj)) = sources.get_mut(source) else { continue };
            if let Some(Json::Array(list)) = obj.get_mut("days") {
                list.push(object! { "date" => *date, "totalTokens" => *tokens, "requests" => 1 }.into());
            }
            if let Some(Json::Object(summary)) = obj.get_mut("summary") {
                let total = summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0) + tokens;
                let requests = summary.get("requests").and_then(Json::number).unwrap_or(0.0) + 1.0;
                summary.insert("totalTokens", total);
                summary.insert("requests", requests);
            }
        }
        store
            .upsert_usage(
                &UsageInput {
                    device_id: id.into(),
                    name: name.into(),
                    os: os.into(),
                    arch: "aarch64".into(),
                    version: "6.0.54".into(),
                    usage_payload: object! {
                        "schema" => 1,
                        "device" => id,
                        "name" => name,
                        "updatedAt" => at,
                        "ranges" => object! { "all" => object! { "start" => 0, "end" => at, "sources" => sources } },
                    },
                    balances: None,
                    subscriptions: None,
                },
                at,
            )
            .unwrap();
    }

    pub(super) fn row<'a>(snapshot: &'a Object, id: &str) -> &'a Json {
        snapshot
            .get("dashboard")
            .and_then(|d| d.get("deviceList"))
            .and_then(Json::as_array)
            .and_then(|list| list.iter().find(|r| r.get("id").and_then(Json::as_str) == Some(id)))
            .expect("the device is listed")
    }

    /// A reinstall's old row: left out of the totals and marked on the board, but on its own page it shows its own
    /// figures, not "未计入" over an empty page (R15-05).
    #[test]
    fn a_replaced_computer_shows_its_own_figures_on_its_own_page() {
        let (store, dir) = open("own-page");
        let now = 1_800_100_000.0;
        let days = [("claude", "2026-11-01", 100.0), ("claude", "2026-11-02", 200.0), ("claude", "2026-11-03", 300.0)];
        upload(&store, "stu-old", "Studio", "macos", now - 7200.0, &days);
        let mut newer = days.to_vec();
        newer.push(("claude", "2026-11-04", 400.0));
        upload(&store, "stu-new", "Studio", "macos", now - 60.0, &newer);
        let none = |_: &str| None;

        let board = store.snapshot("all", "tool", None, now, None, none).unwrap();
        let old = row(&board, "stu-old");
        assert!(old.get("replacedBy").and_then(Json::as_str).is_some_and(|s| s.starts_with("Studio")));
        assert_eq!(old.get("fresh"), Some(&Json::Bool(false)));

        let own = store.snapshot("all", "tool", Some("stu-old"), now, None, none).unwrap();
        let old = row(&own, "stu-old");
        assert!(old.get("replacedBy").and_then(Json::as_str).is_some_and(|s| s.starts_with("Studio")));
        assert_eq!(old.get("fresh"), Some(&Json::Bool(true)));
        assert_eq!(old.get("tokens").and_then(Json::integer), Some(600));
        let providers = own.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].get("tokens").and_then(Json::number), Some(600.0));
        // Beside it the new one, not on its page, stays as on the board.
        assert_eq!(row(&own, "stu-new").get("fresh"), Some(&Json::Bool(true)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn replaced_by(store: &HubStore, now: f64, id: &str) -> Option<String> {
        let board = store.snapshot("all", "tool", None, now, None, |_| None).unwrap();
        row(&board, id).get("replacedBy").and_then(Json::as_str).map(String::from)
    }

    /// Two computers left with a default name: a lightly used one gone quiet is not taken for a reinstall of a busy
    /// one whose days merely hold more, nor one heard from beside it, nor one with a single day to go by (R15-12). A
    /// true reinstall still is.
    #[test]
    fn a_light_second_computer_of_one_name_is_not_taken_for_a_reinstall() {
        let (store, dir) = open("reinstall");
        let now = 1_800_200_000.0;
        let busy = [
            ("claude", "2026-11-01", 300_000.0),
            ("claude", "2026-11-02", 250_000.0),
            ("claude", "2026-11-03", 400_000.0),
            ("codex", "2026-11-03", 90_000.0),
            ("claude", "2026-11-04", 380_000.0),
        ];
        // The light one went quiet an hour ago; the busy one first reported after (its first report says nothing).
        upload(
            &store,
            "light",
            "MacBook Pro",
            "macos",
            now - 3600.0,
            &[("claude", "2026-11-01", 3_000.0), ("claude", "2026-11-02", 2_000.0), ("claude", "2026-11-03", 4_000.0)],
        );
        upload(&store, "busy", "MacBook Pro", "macos", now - 60.0, &busy);
        assert_eq!(replaced_by(&store, now, "light"), None);

        // The same logs on both, but the newer one reported while the older one still did: two computers.
        upload(&store, "lab-b", "ubuntu", "linux", now - 7000.0, &[("codex", "2026-11-05", 10.0)]);
        let lab = [("codex", "2026-11-01", 500.0), ("codex", "2026-11-02", 700.0)];
        upload(&store, "lab-a", "ubuntu", "linux", now - 3600.0, &lab);
        upload(&store, "lab-b", "ubuntu", "linux", now - 60.0, &lab);
        assert_eq!(replaced_by(&store, now, "lab-a"), None);

        // One day only: too little to tell.
        upload(&store, "once", "Studio", "macos", now - 3600.0, &[("claude", "2026-11-01", 900.0)]);
        upload(
            &store,
            "steady",
            "Studio",
            "macos",
            now - 60.0,
            &[("claude", "2026-11-01", 900.0), ("claude", "2026-11-02", 800.0)],
        );
        assert_eq!(replaced_by(&store, now, "once"), None);

        // A reinstall: the old one stopped, the new one read its logs again (one more tool turned on since, and the
        // old one's last day went on), with its June cleaned from disk.
        upload(
            &store,
            "re-old",
            "Mini",
            "macos",
            now - 3600.0,
            &[
                ("claude", "2026-06-01", 5_000.0),
                ("claude", "2026-11-01", 100.0),
                ("claude", "2026-11-02", 200.0),
                ("claude", "2026-11-03", 300.0),
            ],
        );
        upload(
            &store,
            "re-new",
            "Mini",
            "macos",
            now - 60.0,
            &[
                ("claude", "2026-11-01", 100.0),
                ("claude", "2026-11-02", 200.0),
                ("gemini", "2026-11-02", 50_000.0),
                ("claude", "2026-11-03", 900.0),
                ("claude", "2026-11-04", 400.0),
            ],
        );
        assert!(replaced_by(&store, now, "re-old").is_some_and(|s| s.starts_with("Mini")));

        // By name the old row is not counted again beside the new one; by its id it is shown on its own.
        let by_name = store.snapshot("all", "tool", Some("Mini"), now, None, |_| None).unwrap();
        let providers = by_name.get("dashboard").and_then(|d| d.get("providers")).and_then(Json::as_array).unwrap();
        let claude = providers.iter().find(|p| p.get("id").and_then(Json::as_str) == Some("claude")).unwrap();
        assert_eq!(claude.get("tokens").and_then(Json::number), Some(1600.0));
        let overview = store.overview("all", Some("Mini"), now, None).unwrap();
        assert_eq!(overview.get("summary").and_then(|s| s.get("totalDevices")).and_then(Json::integer), Some(1));
        let devices = overview.get("devices").and_then(Json::as_array).unwrap();
        let old = devices.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("re-old")).unwrap();
        assert!(old.get("replacedBy").and_then(Json::as_str).is_some_and(|s| s.starts_with("Mini")));
        assert_eq!(old.get("fresh"), Some(&Json::Bool(false)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Hub from before it kept when it first heard from a device: its rows are given the earliest time they keep, so
    /// two computers of one name that reported side by side before the upgrade are still told apart once the busy one
    /// reports again, and a reinstall from before the upgrade is still one (R17-10).
    #[test]
    fn rows_from_before_first_seen_was_kept_keep_two_computers_of_one_name_apart() {
        let (store, dir) = open("first-seen");
        let now = 1_800_250_000.0;
        let lab = [("codex", "2026-11-01", 500.0), ("codex", "2026-11-02", 700.0)];
        // Two computers named ubuntu with the same logs: lab-b's usage went up two hours ago, and it is still heard
        // from; lab-a went quiet an hour ago, after it.
        upload(&store, "lab-b", "ubuntu", "linux", now - 7000.0, &lab);
        upload(&store, "lab-a", "ubuntu", "linux", now - 3600.0, &lab);
        // A reinstall: re-old stopped an hour ago, re-new began after it.
        let mini = [("claude", "2026-11-01", 100.0), ("claude", "2026-11-02", 200.0), ("claude", "2026-11-03", 300.0)];
        upload(&store, "re-old", "Mini", "macos", now - 3600.0, &mini);
        upload(&store, "re-new", "Mini", "macos", now - 3000.0, &mini);
        // As a Hub before the column kept them: no first_seen, the busy ones' heartbeats a minute ago.
        let db = store.db().unwrap();
        db.run(
            "UPDATE devices SET last_heartbeat = ? WHERE device_id IN ('lab-b', 're-new')",
            &[Value::Real(now - 60.0)],
        )
        .unwrap();
        db.execute("ALTER TABLE devices DROP COLUMN first_seen;").unwrap();
        drop(db);
        drop(store);

        let store = HubStore::open(&dir).unwrap();
        fn first(store: &HubStore, id: &str) -> f64 {
            store
                .db()
                .unwrap()
                .first("SELECT first_seen FROM devices WHERE device_id = ?", &[Value::Text(id.into())])
                .unwrap()
                .and_then(|row| database::double(&row[0]))
                .unwrap()
        }
        assert_eq!(first(&store, "lab-b"), now - 7000.0, "its usage, older than its heartbeat");
        assert_eq!(first(&store, "lab-a"), now - 3600.0);
        // lab-b reports again: it keeps the time it was first heard from, from before lab-a went quiet.
        upload(&store, "lab-b", "ubuntu", "linux", now, &lab);
        assert_eq!(first(&store, "lab-b"), now - 7000.0);
        assert_eq!(replaced_by(&store, now, "lab-a"), None, "two computers, not a reinstall");
        assert!(replaced_by(&store, now, "re-old").is_some_and(|by| by.starts_with("Mini")), "still a reinstall");

        // A Hub that already had the column fills the rows that haven't reported since, and keeps the others.
        store.db().unwrap().run("UPDATE devices SET first_seen = 0 WHERE device_id = 'lab-a'", &[]).unwrap();
        drop(store);
        let store = HubStore::open(&dir).unwrap();
        assert_eq!(first(&store, "lab-a"), now - 3600.0);
        assert_eq!(first(&store, "lab-b"), now - 7000.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a desktop pulls leaves out a row a reinstall replaced: the reinstalled computer would otherwise merge its
    /// own old history beside its new one. The tag changes when a row turns out replaced, so the desktop reads again
    /// and drops its copy (R15-06).
    #[test]
    fn a_desktop_does_not_pull_a_row_a_reinstall_replaced() {
        let (store, dir) = open("pull");
        let now = 1_800_300_000.0;
        let days = [("claude", "2026-11-01", 100.0), ("claude", "2026-11-02", 200.0), ("claude", "2026-11-03", 300.0)];
        upload(&store, "stu-old", "Studio", "macos", now - 7200.0, &days);
        upload(
            &store,
            "stu-new",
            "Studio",
            "macos",
            now - 60.0,
            &[days[0], days[1], days[2], ("claude", "2026-11-04", 9.0)],
        );
        upload(&store, "box", "Box", "linux", now - 100.0, &[("codex", "2026-11-02", 50.0)]);
        let ids = |payloads: Vec<Json>| -> Vec<String> {
            payloads.iter().filter_map(|p| p.get("device").and_then(Json::as_str).map(String::from)).collect()
        };

        let payloads = |exclude, overlay| store.device_payloads_tagged(exclude, now, overlay).unwrap().1;
        assert_eq!(ids(payloads(Some("stu-new"), None)), vec!["box".to_string()]);
        assert_eq!(ids(payloads(Some("box"), None)), vec!["stu-new".to_string()]);

        // While the old row was still heard from it was another computer, and pulled; once it is found replaced the
        // tag moves on.
        let still_on: OnlineOverlay = HashMap::from([("stu-old".to_string(), (true, now - 30.0, 0, 0.0))]);
        assert_eq!(payloads(Some("box"), Some(&still_on)).len(), 2);
        assert_ne!(
            store.device_payloads_tag(Some("box"), now, Some(&still_on)).unwrap(),
            store.device_payloads_tag(Some("box"), now, None).unwrap()
        );

        // R17-11: the tag every desktop polls with is read without the uploads, reading only the histories a reinstall
        // check needs, and is the tag the payloads are sent with, read with them.
        for overlay in [None, Some(&still_on)] {
            for exclude in [None, Some("box"), Some("stu-new"), Some("stu-old")] {
                let (tag, _) = store.device_payloads_tagged(exclude, now, overlay).unwrap();
                assert_eq!(store.device_payloads_tag(exclude, now, overlay).unwrap(), tag, "{exclude:?}");
            }
        }
        let heads = store.pull_rows(&store.db().unwrap(), false).unwrap();
        assert_eq!(heads.len(), 3);
        assert!(heads.iter().all(|row| row[10] == Value::Null && row[11] == Value::Null && row[12] == Value::Null));
        assert!(heads.iter().all(|row| database::int(&row[14]) == Some(1)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The statistics' tag follows who is online, not when each was last heard or what it is doing: a device going
    /// quiet changes it, a heartbeat does not (R15-11).
    #[test]
    fn the_statistics_tag_changes_when_a_device_goes_quiet() {
        let device = |on: bool, seen: f64, rate: f64| (on, seen, 1, rate);
        let both: OnlineOverlay =
            HashMap::from([("a".to_string(), device(true, 10.0, 5.0)), ("b".to_string(), device(true, 12.0, 0.0))]);
        let later: OnlineOverlay =
            HashMap::from([("b".to_string(), device(true, 40.0, 3.0)), ("a".to_string(), device(true, 42.0, 0.0))]);
        let a_quiet: OnlineOverlay =
            HashMap::from([("a".to_string(), device(false, 10.0, 0.0)), ("b".to_string(), device(true, 40.0, 0.0))]);
        let a_gone: OnlineOverlay = HashMap::from([("b".to_string(), device(true, 40.0, 0.0))]);
        assert_eq!(online_tag(&both), online_tag(&later));
        assert_ne!(online_tag(&both), online_tag(&a_quiet));
        assert_eq!(online_tag(&a_quiet), online_tag(&a_gone));
    }

    /// Two keys of one DeepSeek account on two computers, one of whose last refresh failed: its last reading is the
    /// account's balance all the same, counted once, and the total isn't marked failed when the other read it. The key
    /// left out says so (R15-10).
    #[test]
    fn a_failed_key_of_one_account_is_still_counted_once() {
        let now = 1_800_400_000.0;
        let key = |fp: &str, amount: f64, at: f64, failed: bool| -> Json {
            object! {
                "fingerprint" => fp, "label" => "默认", "kind" => "balance", "amount" => amount, "currency" => "CNY",
                "value" => format!("余额 ¥{amount:.2}"), "asOf" => at, "failed" => failed,
            }
            .into()
        };
        let report = |keys: Vec<Json>| {
            vec![Json::Object(object! { "id" => "deepseek", "label" => "DeepSeek", "keys" => Json::Array(keys) })]
        };
        let headline = |laptop: Vec<Json>, server: Vec<Json>| {
            let mut map: HashMap<String, ApiServiceMerge> = HashMap::new();
            merge_api_items(&mut map, &report(laptop), now - 60.0, "Laptop");
            merge_api_items(&mut map, &report(server), now - 30.0, "Server");
            let (_, (_, obj, _)) = finalize_api_services(map).remove(0);
            obj
        };

        // The server's refresh failed a few minutes after it last read ¥223.30.
        let obj = headline(
            vec![key("key:laptop000001", 223.30, now - 30.0, false)],
            vec![key("key:server000001", 223.30, now - 300.0, true)],
        );
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("余额 ¥223.30 (2)"));
        let notes: Vec<&str> = obj
            .get("details")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|d| d.get("detail").and_then(Json::as_str))
            .collect();
        assert_eq!(notes.len(), 1);
        assert!(notes[0].starts_with("与「默认 · Laptop」同一账号"));

        // Both failed: still once, and marked.
        let obj = headline(
            vec![key("key:laptop000001", 223.30, now - 200.0, true)],
            vec![key("key:server000001", 223.30, now - 300.0, true)],
        );
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("余额 ¥223.30 (2) · 刷新失败"));

        // Two accounts, one failed: both counted, the total marked.
        let obj = headline(
            vec![key("key:laptop000001", 10.0, now - 30.0, false)],
            vec![key("key:server000001", 20.0, now - 300.0, true)],
        );
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("余额 ¥30.00 (2) · 刷新失败"));
    }

    fn account(fp: &str, used: f64, at: f64, stale: bool, switched: bool) -> Json {
        let level = if used >= 100.0 { "critical" } else { "normal" };
        object! {
            "fingerprint" => fp, "label" => fp, "value" => format!("本周已用 {used}%"), "percent" => used,
            "level" => level, "asOf" => at, "stale" => stale, "switched" => switched,
            "gauges" => Json::Array(vec![object! { "label" => "本周", "used" => used, "level" => level }.into()]),
        }
        .into()
    }

    fn merged(readings: &[(&str, &str, Vec<Json>)]) -> Object {
        let mut map: HashMap<String, SubServiceMerge> = HashMap::new();
        for (device, name, accounts) in readings {
            let item = Json::Object(
                object! { "id" => "claude-subscription", "label" => "Claude", "accounts" => Json::Array(accounts.clone()) },
            );
            merge_sub_items(&mut map, &[item], 0.0, device, name);
        }
        finalize_sub_services(map, true).remove(0).1.1
    }

    fn order(obj: &Object) -> Vec<String> {
        obj.get("accounts")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|a| a.get("label").and_then(Json::as_str).map(String::from))
            .collect()
    }

    /// The account in use heads even while its reading is stale, over one switched away from ten days ago at a higher
    /// figure; in the list, ones still signed in come before ones switched away from (R15-13).
    #[test]
    fn an_account_switched_away_from_never_heads_one_still_in_use() {
        let now = 1_800_500_000.0;
        let obj = merged(&[(
            "mac",
            "Mac",
            vec![
                account("in-use", 15.0, now - 600.0, true, false),
                account("old", 90.0, now - 10.0 * 86400.0, false, true),
            ],
        )]);
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("本周已用 15%"));
        assert_eq!(order(&obj), vec!["in-use", "old"]);

        // A live reading an hour and more behind the newest still comes before a switched-away one read since.
        let obj = merged(&[
            (
                "mac",
                "Mac",
                vec![account("now", 10.0, now, false, false), account("gone", 95.0, now - 1800.0, false, true)],
            ),
            ("box", "Box", vec![account("asleep", 60.0, now - 7200.0, false, false)]),
        ]);
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("本周已用 10%"));
        assert_eq!(order(&obj), vec!["now", "asleep", "gone"]);
    }

    fn confirmers(json: Option<&Json>) -> Vec<String> {
        json.and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| c.get("device").and_then(Json::as_str).map(String::from))
            .collect()
    }

    /// Who confirms an account used up follows the reading shown: a later reading below the limit drops the earlier
    /// confirmations, and a switched-away reading shown has none (R15-13).
    #[test]
    fn used_up_confirmations_go_with_the_reading_shown() {
        let now = 1_800_600_000.0;
        // Mac read it used up; Box read it reset since; Desk reads it used up again.
        let obj = merged(&[
            ("mac", "Mac", vec![account("shared", 100.0, now - 900.0, false, false)]),
            ("box", "Box", vec![account("shared", 30.0, now - 600.0, false, false)]),
        ]);
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("本周已用 30%"));
        assert!(confirmers(obj.get("confirmedBy")).is_empty());
        let obj = merged(&[
            ("mac", "Mac", vec![account("shared", 100.0, now - 900.0, false, false)]),
            ("box", "Box", vec![account("shared", 30.0, now - 600.0, false, false)]),
            ("desk", "Desk", vec![account("shared", 100.0, now - 60.0, false, false)]),
        ]);
        assert_eq!(confirmers(obj.get("confirmedBy")), vec!["Desk"]);
        let gauge = obj.get("gauges").and_then(Json::as_array).unwrap()[0].clone();
        assert_eq!(confirmers(gauge.get("confirmedBy")), vec!["Desk"]);

        // Mac read it used up; a switched-away snapshot of it more than ten minutes newer is what shows: no one confirms.
        let obj = merged(&[
            ("mac", "Mac", vec![account("shared", 100.0, now - 3600.0, false, false)]),
            ("box", "Box", vec![account("shared", 100.0, now - 60.0, false, true)]),
        ]);
        assert!(confirmers(obj.get("confirmedBy")).is_empty());
        let gauge = obj.get("gauges").and_then(Json::as_array).unwrap()[0].clone();
        assert!(confirmers(gauge.get("confirmedBy")).is_empty());
    }

    /// Who confirms an account used up only goes with a shown reading that is itself used up (R17-04): a placeholder
    /// sent without being marked stale (待同步 for an account just signed in to, 打开 Antigravity 后显示) newer than a
    /// used-up reading has no confirmers, and neither has a reading below the limit that won a same-second tie for
    /// having more to show. The used-up one winning such a tie keeps its own computer as confirmer.
    #[test]
    fn used_up_confirmations_follow_only_a_shown_reading_that_is_used_up() {
        let now = 1_800_650_000.0;
        let placeholder = |text: &str, at: f64| -> Json {
            object! {
                "fingerprint" => "shared", "label" => "shared", "value" => text, "level" => "normal", "asOf" => at,
                "stale" => false, "switched" => false,
            }
            .into()
        };
        let richer = |reading: Json| -> Json {
            let mut reading = reading.as_object().unwrap().clone();
            reading.insert(
                "details",
                Json::Array(vec![
                    object! { "label" => "重置", "value" => "明天 09:00", "children" => Json::Array(vec![]) }.into(),
                ]),
            );
            reading.into()
        };

        for text in ["待同步", "打开 Antigravity 后显示"] {
            let obj = merged(&[
                ("mac", "Mac", vec![account("shared", 100.0, now - 120.0, false, false)]),
                ("box", "Box", vec![placeholder(text, now - 60.0)]),
            ]);
            assert_eq!(obj.get("value").and_then(Json::as_str), Some(text));
            assert!(confirmers(obj.get("confirmedBy")).is_empty(), "{text}");
            // With another account beside it, in the list as in the headline.
            let obj = merged(&[
                ("mac", "Mac", vec![account("shared", 100.0, now - 120.0, false, false)]),
                ("box", "Box", vec![placeholder(text, now - 60.0), account("other", 20.0, now - 60.0, false, false)]),
            ]);
            let accounts = obj.get("accounts").and_then(Json::as_array).unwrap();
            let shared =
                accounts.iter().find(|a| a.get("fingerprint").and_then(Json::as_str) == Some("shared")).unwrap();
            assert_eq!(shared.get("value").and_then(Json::as_str), Some(text));
            assert!(confirmers(shared.get("confirmedBy")).is_empty(), "{text}");
            assert!(confirmers(obj.get("confirmedBy")).is_empty(), "{text}");
        }

        // Read in the same second: 30% with more to show wins, and no one confirms it used up.
        let obj = merged(&[
            ("mac", "Mac", vec![account("shared", 100.0, now - 60.0, false, false)]),
            ("box", "Box", vec![richer(account("shared", 30.0, now - 60.0, false, false))]),
        ]);
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("本周已用 30%"));
        assert!(confirmers(obj.get("confirmedBy")).is_empty());
        let gauge = obj.get("gauges").and_then(Json::as_array).unwrap()[0].clone();
        assert!(gauge.get("confirmedBy").is_none(), "a window below the limit has no confirmers");

        // The other way round: 100% wins the tie and its computer confirms it, the same-second 30% being no later.
        let obj = merged(&[
            ("box", "Box", vec![account("shared", 30.0, now - 60.0, false, false)]),
            ("mac", "Mac", vec![richer(account("shared", 100.0, now - 60.0, false, false))]),
        ]);
        assert_eq!(obj.get("value").and_then(Json::as_str), Some("本周已用 100%"));
        assert_eq!(confirmers(obj.get("confirmedBy")), vec!["Mac"]);
        let gauge = obj.get("gauges").and_then(Json::as_array).unwrap()[0].clone();
        assert_eq!(confirmers(gauge.get("confirmedBy")), vec!["Mac"]);
    }

    /// One spelling of a name everywhere: " mac" and "Mac" are told apart on the board as the reinstall check
    /// groups them, and a filter by name finds both (R15-27).
    #[test]
    fn a_device_name_is_compared_one_way_everywhere() {
        let (store, dir) = open("names");
        let now = 1_800_700_000.0;
        upload(&store, "mac-aaaa", "Mac", "macos", now - 60.0, &[("claude", "2026-11-01", 10.0)]);
        upload(&store, "mac-bbbb", " mac", "macos", now - 60.0, &[("claude", "2026-11-02", 20.0)]);
        let board = store.snapshot("all", "tool", None, now, None, |_| None).unwrap();
        for id in ["mac-aaaa", "mac-bbbb"] {
            let name = row(&board, id).get("name").and_then(Json::as_str).unwrap().to_string();
            assert!(name.ends_with(&format!("({})", &id[..6])), "{name}");
        }
        let overview = store.overview("all", None, now, None).unwrap();
        let names: Vec<&str> = overview
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|d| d.get("name").and_then(Json::as_str))
            .collect();
        assert!(names.iter().all(|n| n.contains("(mac-")), "{names:?}");
        let by_name = store.overview("all", Some("MAC"), now, None).unwrap();
        assert_eq!(by_name.get("summary").and_then(|s| s.get("tokens")).and_then(Json::integer), Some(30));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A device's hours today in the zone its upload names for the whole payload: Lord Howe's 5 April 2026 lasts
    /// 24.5 hours, and 24 hours and 10 minutes in it is still that day (R15-27).
    #[test]
    fn a_devices_hours_today_follow_its_zone_on_a_day_the_clocks_change() {
        let start = jiff::civil::date(2026, 4, 5).in_tz("Australia/Lord_Howe").unwrap().timestamp().as_second();
        let now = (start + 24 * 3600 + 600) as f64;
        let usage = object! {
            "schema" => 1,
            "tz" => "Australia/Lord_Howe",
            "ranges" => object! {
                "today" => object! {
                    "start" => start, "end" => now, "day" => "2026-04-05",
                    "sources" => object! {
                        "claude" => object! { "hours" => Json::Array(vec![object! { "timestamp" => start + 3600, "totalTokens" => 50 }.into()]) },
                    },
                },
            },
        };
        let hours = device_today_hours(&usage, now - 60.0, now);
        assert_eq!(hours.get(1), Some(&50));
    }

    /// The fingerprints' secret is made once: two first starts at once agree on it, and one that can't be read is
    /// not written over (R15-27).
    #[test]
    fn the_hubs_secret_is_made_once_and_never_written_over() {
        for round in 0..10 {
            let dir = std::env::temp_dir()
                .join(format!("starmeter-hub-salt-{round}-{}", starmeter_core::runtime::random_hex(6)));
            std::fs::create_dir_all(&dir).unwrap();
            let salts: Vec<String> = std::thread::scope(|scope| {
                let starts: Vec<_> = (0..6).map(|_| scope.spawn(|| account_salt(&dir).unwrap())).collect();
                starts.into_iter().map(|start| start.join().unwrap()).collect()
            });
            assert!(salts.windows(2).all(|pair| pair[0] == pair[1]), "{salts:?}");
            assert_eq!(std::fs::read_to_string(dir.join("account-salt")).unwrap().trim(), salts[0]);
            assert!(std::fs::read_dir(&dir).unwrap().count() == 1, "nothing left aside");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir()
                .join(format!("starmeter-hub-salt-locked-{}", starmeter_core::runtime::random_hex(6)));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("account-salt");
            let kept = "k".repeat(40);
            std::fs::write(&path, &kept).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            // Root reads it anyway; there is nothing to check then.
            if std::fs::read_to_string(&path).is_err() {
                assert!(account_salt(&dir).is_err());
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
                assert_eq!(std::fs::read_to_string(&path).unwrap(), kept);
            }
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(account_salt(&dir).unwrap(), kept);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn r22_credits_unpriced_and_free_models_keep_their_units_across_devices() {
        let (store, dir) = open("pricing");
        let now = 1_800_800_000.0;
        let tool = |model: &str, tokens: i64, credits: f64, missing: i64, cost: f64| {
            let summary = object! {
                "totalTokens" => tokens, "requests" => 1, "credits" => credits,
                "unpricedRequests" => missing, "estimatedCostUsd" => cost,
            };
            let mut row = summary.clone();
            row.insert("model", model);
            object! { "summary" => summary, "models" => Json::Array(vec![row.into()]) }
        };
        let send = |id: &str, sources: Object| {
            store.upsert_usage(&UsageInput {
                device_id: id.into(), name: id.into(), os: "macos".into(), arch: "arm64".into(), version: "6.0.63".into(),
                usage_payload: object! {
                    "schema" => 1, "device" => id, "name" => id, "updatedAt" => now,
                    "ranges" => object! { "all" => object! { "start" => 0, "end" => now, "sources" => sources } },
                },
                balances: None, subscriptions: None,
            }, now).unwrap();
        };
        send(
            "a",
            object! {
                "qoder" => tool("qfmodel", 0, 5.0, 1, 0.0),
                "claude" => tool("new-model", 80, 0.0, 1, 0.0),
            },
        );
        send(
            "b",
            object! {
                "codex" => tool("free", 100, 0.0, 0, 0.0),
                "claude" => tool("new-model-20261201", 120, 0.0, 0, 1.25),
                "magpie" => tool("qfmodel", 90, 0.0, 0, 0.5),
            },
        );
        fn find<'a>(snap: &'a Object, list: &str, id: &str) -> &'a Json {
            snap.get("dashboard")
                .unwrap()
                .get(list)
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r.get("id").and_then(Json::as_str) == Some(id))
                .unwrap()
        }
        let one = store.snapshot("all", "model", Some("a"), now, None, |_| None).unwrap();
        assert_eq!(row(&one, "a").get("costUsd"), Some(&Json::Null));
        for (list, credit_id, unknown_id) in
            [("providers", "qoder", "claude"), ("cards", "model:qfmodel", "model:new-model")]
        {
            let credit = find(&one, list, credit_id);
            assert_eq!(credit.get("cost"), Some(&Json::Null));
            assert_eq!(credit.get("credits").and_then(Json::number), Some(5.0));
            let detail = &credit.get("models").unwrap().as_array().unwrap()[0];
            assert_eq!(detail.get("credits").and_then(Json::number), Some(5.0));
            assert_eq!(detail.get("share").and_then(Json::number), Some(1.0));
            let unknown = find(&one, list, unknown_id);
            assert_eq!(unknown.get("cost"), Some(&Json::Null));
            assert_eq!(unknown.get("status").and_then(Json::as_str), Some("费用待定价"));
        }
        let all = store.snapshot("all", "model", None, now, None, |_| None).unwrap();
        let free = find(&all, "cards", "model:free");
        assert_eq!(free.get("cost").and_then(Json::number), Some(0.0));
        for (list, id) in [("providers", "claude"), ("cards", "model:new-model")] {
            let mixed = find(&all, list, id);
            assert_eq!(mixed.get("cost").and_then(Json::number), Some(1.25));
            assert_eq!(mixed.get("unpriced").and_then(Json::integer), Some(1));
            assert_eq!(mixed.get("priceNote").and_then(Json::as_str), Some("1 次未定价"));
        }
        let both = find(&all, "cards", "model:qfmodel");
        assert_eq!(both.get("credits").and_then(Json::number), Some(5.0));
        assert_eq!(both.get("cost").and_then(Json::number), Some(0.5));
        let rows = both.get("models").unwrap().as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get("tokens").and_then(Json::number), Some(90.0));
        assert_eq!(rows[1].get("credits").and_then(Json::number), Some(5.0));
        assert!(rows.iter().all(|r| r.get("share").and_then(Json::number) == Some(1.0)));

        // An older upload has no canonical estimate. Its alias must be summed once with the other
        // devices' price even if another field on the same record also carries it.
        let amount = object! { "totalTokens" => 20, "requests" => 1, "costUsd" => 0.75, "cost" => 0.75 };
        let mut model = amount.clone();
        model.insert("model", "new-model");
        send("legacy", object! { "claude" => object! { "summary" => amount, "models" => vec![model] } });
        let all = store.snapshot("all", "model", None, now, None, |_| None).unwrap();
        for (list, id) in [("providers", "claude"), ("cards", "model:new-model")] {
            let mixed = find(&all, list, id);
            assert_eq!(mixed.get("cost").and_then(Json::number), Some(2.0));
            let details = mixed.get("models").unwrap().as_array().unwrap();
            assert_eq!(details.len(), 1);
            assert_eq!(details[0].get("priceNote").and_then(Json::as_str), Some("1 次未定价"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A device row names its four busiest tools and says how many it used, so the board can show +N for the rest
    /// (R15-22).
    #[test]
    fn a_device_row_says_how_many_tools_it_used() {
        let (store, dir) = open("tools");
        let now = 1_800_800_000.0;
        let tools = ["claude", "codex", "gemini", "qoder", "opencode", "workbuddy"];
        let days: Vec<(&str, &str, f64)> =
            tools.iter().enumerate().map(|(i, tool)| (*tool, "2026-11-01", 1000.0 - i as f64 * 100.0)).collect();
        upload(&store, "many", "Many", "linux", now - 60.0, &days);
        upload(&store, "two", "Two", "linux", now - 60.0, &days[..2]);
        let board = store.snapshot("all", "tool", None, now, None, |_| None).unwrap();
        let many = row(&board, "many");
        let shown: Vec<&str> = many
            .get("tools")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|t| t.get("id").and_then(Json::as_str))
            .collect();
        assert_eq!(shown, vec!["claude", "codex", "gemini", "qoder"]);
        assert_eq!(many.get("toolCount").and_then(Json::integer), Some(6));
        assert_eq!(row(&board, "two").get("toolCount").and_then(Json::integer), Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
