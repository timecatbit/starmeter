//! In-memory live status, adaptive heartbeat pacing, 5-minute speed history, and recent activity events
//! for Starmeter Hub (`crates/hub/DESIGN.md` §5, §6.1).

use std::collections::{BTreeMap, HashMap, VecDeque};

use starmeter_core::devices::range_is_fresh;
use starmeter_core::json::{Json, Object};
use starmeter_core::object;
use starmeter_core::tally::local_day;

pub const LEGACY_ONLINE_TIMEOUT_SECS: f64 = 300.0;
const WATCH_TTL_SECS: f64 = 20.0;
const FRESH_TTL_SECS: f64 = 20.0;
const SEND_USAGE_COOLDOWN_SECS: f64 = 30.0;
const FRESH_USAGE_STALE_SECS: f64 = 60.0;
const DB_WRITE_INTERVAL_SECS: f64 = 60.0;
const SAMPLE_RETENTION_SECS: f64 = 300.0;
const MAX_SAMPLES: usize = 20_000;
const MAX_EVENTS: usize = 30;

#[derive(Clone, Debug, Default)]
pub struct TodaySummary {
    pub day: String,
    pub start: Option<f64>,
    pub tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: Option<f64>,
    pub requests: i64,
}

#[derive(Clone, Debug)]
pub struct HeartbeatPacket {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub state: Option<String>,
    pub running_sessions: i64,
    pub active_tools: Vec<String>,
    pub output_rate: f64,
    pub tool_rates: BTreeMap<String, f64>,
    pub today: Option<TodaySummary>,
    pub usage_rev: Option<String>,
    /// `Some(true)` = supports & allows live; `Some(false)` = new protocol but live disabled or unsupported (e.g. SwiftBar);
    /// `None` = legacy client without new heartbeat protocol.
    pub live: Option<bool>,
    /// Optional reason when `live == Some(false)` (e.g. `"swiftbar"` vs `"off"`).
    pub live_reason: Option<String>,
}

#[derive(Clone, Debug)]
pub struct HeartbeatReply {
    pub next: u64,
    pub mode: &'static str,
    pub send_usage: bool,
    pub persist_db: bool,
}

#[derive(Clone, Debug)]
pub struct DeviceSeed {
    pub device_id: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub last_heartbeat: f64,
    pub last_usage_at: f64,
    pub running_sessions: i64,
    pub output_rate: f64,
    pub active_tools: Vec<String>,
    pub usage_today_day: Option<String>,
    pub usage_today_start: Option<f64>,
}

#[derive(Clone, Debug)]
struct DeviceLive {
    id: String,
    name: String,
    os: String,
    arch: String,
    version: String,
    last_seen: f64,
    last_usage: f64,
    last_db_write: f64,
    persisted: bool,
    protocol_new: bool,
    live_capable: bool,
    live_reason: Option<String>,
    last_next: u64,
    live_commanded: bool,
    live_confirmed: bool,
    state: String,
    running_sessions: i64,
    active_tools: Vec<String>,
    output_rate: f64,
    tool_rates: BTreeMap<String, f64>,
    today: Option<TodaySummary>,
    today_at: f64,
    usage_today_day: Option<String>,
    usage_today_start: Option<f64>,
    stored_usage_rev: Option<String>,
    last_send_usage_at: f64,
    was_online: bool,
}

#[derive(Clone, Debug)]
struct RateSample {
    seq: u64,
    t: f64,
    device: String,
    rate: f64,
    tools: BTreeMap<String, f64>,
}

#[derive(Clone, Debug)]
struct LiveEvent {
    seq: u64,
    t: f64,
    device: String,
    name: String,
    kind: &'static str,
    tools: Vec<String>,
}

pub struct LiveState {
    heartbeat_secs: u64,
    live_interval_secs: u64,
    usage_version: u64,
    sample_seq: u64,
    watch_all_until: f64,
    watch_device_until: HashMap<String, f64>,
    fresh_until: f64,
    devices: HashMap<String, DeviceLive>,
    samples: VecDeque<RateSample>,
    events: VecDeque<LiveEvent>,
}

impl LiveState {
    pub fn new(heartbeat_secs: u64, live_interval_secs: u64, seeds: Vec<DeviceSeed>) -> Self {
        let mut devices = HashMap::new();
        for seed in seeds {
            let state = if seed.running_sessions > 0 || seed.output_rate > 0.0 {
                "working".to_string()
            } else {
                "idle".to_string()
            };
            devices.insert(
                seed.device_id.clone(),
                DeviceLive {
                    id: seed.device_id,
                    name: seed.name,
                    os: seed.os,
                    arch: seed.arch,
                    version: seed.version,
                    last_seen: seed.last_heartbeat,
                    last_usage: seed.last_usage_at,
                    last_db_write: seed.last_heartbeat,
                    persisted: true,
                    protocol_new: false,
                    live_capable: false,
                    live_reason: None,
                    last_next: heartbeat_secs,
                    live_commanded: false,
                    live_confirmed: false,
                    state,
                    running_sessions: seed.running_sessions,
                    active_tools: seed.active_tools,
                    output_rate: seed.output_rate,
                    tool_rates: BTreeMap::new(),
                    today: None,
                    today_at: 0.0,
                    usage_today_day: seed.usage_today_day,
                    usage_today_start: seed.usage_today_start,
                    stored_usage_rev: None,
                    last_send_usage_at: 0.0,
                    was_online: false,
                },
            );
        }
        Self {
            heartbeat_secs,
            live_interval_secs,
            usage_version: 1,
            sample_seq: 0,
            watch_all_until: 0.0,
            watch_device_until: HashMap::new(),
            fresh_until: 0.0,
            devices,
            samples: VecDeque::new(),
            events: VecDeque::new(),
        }
    }

    pub fn usage_version(&self) -> u64 {
        self.usage_version
    }

    fn is_online(dev: &DeviceLive, now: f64) -> bool {
        if dev.last_seen <= 0.0 {
            return false;
        }
        let timeout =
            if dev.protocol_new { (dev.last_next.max(1) as f64) * 3.0 + 5.0 } else { LEGACY_ONLINE_TIMEOUT_SECS };
        (now - dev.last_seen) <= timeout
    }

    fn wants_live_for(&self, device_id: &str, now: f64) -> bool {
        if self.live_interval_secs == 0 {
            return false;
        }
        if self.watch_all_until > now {
            return true;
        }
        self.watch_device_until.get(device_id).is_some_and(|&until| until > now)
    }

    fn push_event(&mut self, t: f64, device: &str, name: &str, kind: &'static str, tools: Vec<String>) {
        self.sample_seq += 1;
        self.events.push_back(LiveEvent {
            seq: self.sample_seq,
            t,
            device: device.to_string(),
            name: name.to_string(),
            kind,
            tools,
        });
        while self.events.len() > MAX_EVENTS {
            self.events.pop_front();
        }
    }

    fn sweep_offline_events(&mut self, now: f64) {
        let mut went_offline: Vec<(String, String)> = Vec::new();
        for dev in self.devices.values_mut() {
            let online = Self::is_online(dev, now);
            if dev.was_online && !online {
                dev.was_online = false;
                dev.live_commanded = false;
                dev.live_confirmed = false;
                went_offline.push((dev.id.clone(), dev.name.clone()));
            }
        }
        for (id, name) in went_offline {
            self.push_event(now, &id, &name, "offline", Vec::new());
        }
    }

    /// Processes a heartbeat, updates in-memory state + ring buffers, and returns pacing instructions and whether
    /// SQLite should be written (`DESIGN.md` §5.1, §6.1).
    pub fn on_heartbeat(&mut self, pkt: HeartbeatPacket, now: f64) -> HeartbeatReply {
        let is_new_protocol = pkt.live.is_some();
        let live_capable = pkt.live == Some(true);
        let derived_state =
            pkt.state.as_deref().filter(|&s| s == "working" || s == "idle").map(String::from).unwrap_or_else(|| {
                if pkt.running_sessions > 0 || pkt.output_rate > 0.0 {
                    "working".to_string()
                } else {
                    "idle".to_string()
                }
            });

        let wants_live = self.wants_live_for(&pkt.device_id, now);
        let fresh_active = self.fresh_until > now;
        let default_next = self.heartbeat_secs;
        let live_interval = self.live_interval_secs;

        let mut events_to_push: Vec<(String, String, &'static str, Vec<String>)> = Vec::new();

        let (next, mode, send_usage, persist_db, sample_rate, sample_tools) = {
            let dev = self.devices.entry(pkt.device_id.clone()).or_insert_with(|| DeviceLive {
                id: pkt.device_id.clone(),
                name: pkt.name.clone(),
                os: pkt.os.clone(),
                arch: pkt.arch.clone(),
                version: pkt.version.clone(),
                last_seen: 0.0,
                last_usage: 0.0,
                last_db_write: 0.0,
                persisted: false,
                protocol_new: is_new_protocol,
                live_capable,
                live_reason: pkt.live_reason.clone(),
                last_next: default_next,
                live_commanded: false,
                live_confirmed: false,
                state: "idle".to_string(),
                running_sessions: 0,
                active_tools: Vec::new(),
                output_rate: 0.0,
                tool_rates: BTreeMap::new(),
                today: None,
                today_at: 0.0,
                usage_today_day: None,
                usage_today_start: None,
                stored_usage_rev: None,
                last_send_usage_at: 0.0,
                was_online: false,
            });

            let prev_online = dev.was_online && Self::is_online(dev, now);
            let prev_state = dev.state.clone();
            let meta_changed = (!pkt.name.is_empty() && pkt.name != dev.name)
                || (!pkt.os.is_empty() && pkt.os != dev.os)
                || (!pkt.arch.is_empty() && pkt.arch != dev.arch)
                || (!pkt.version.is_empty() && pkt.version != dev.version);

            if !pkt.name.is_empty() {
                dev.name = pkt.name;
            }
            if !pkt.os.is_empty() {
                dev.os = pkt.os;
            }
            if !pkt.arch.is_empty() {
                dev.arch = pkt.arch;
            }
            if !pkt.version.is_empty() {
                dev.version = pkt.version;
            }

            dev.protocol_new = is_new_protocol;
            dev.live_capable = live_capable;
            dev.live_reason = pkt.live_reason;
            dev.last_seen = now;
            dev.was_online = true;
            dev.running_sessions = pkt.running_sessions.max(0);
            dev.output_rate = if pkt.output_rate.is_finite() { pkt.output_rate.max(0.0) } else { 0.0 };
            dev.active_tools = pkt.active_tools;
            dev.tool_rates = pkt.tool_rates;
            dev.today_at = if pkt.today.is_some() { now } else { 0.0 };
            dev.today = pkt.today;
            dev.state = derived_state.clone();

            // Generate activity events on transitions.
            if !prev_online {
                events_to_push.push((dev.id.clone(), dev.name.clone(), "online", Vec::new()));
            }
            if derived_state == "working" && (prev_state != "working" || !prev_online) {
                events_to_push.push((dev.id.clone(), dev.name.clone(), "working", dev.active_tools.clone()));
            } else if derived_state == "idle" && prev_state == "working" && prev_online {
                events_to_push.push((dev.id.clone(), dev.name.clone(), "idle", Vec::new()));
            }

            // Decide pacing mode (`DESIGN.md` §5.1).
            let (mode, next) = if live_capable && wants_live {
                if dev.live_commanded {
                    dev.live_confirmed = true;
                } else {
                    dev.live_commanded = true;
                    dev.live_confirmed = false;
                }
                ("live", live_interval)
            } else {
                dev.live_commanded = false;
                dev.live_confirmed = false;
                ("normal", if dev.live_reason.as_deref() == Some("swiftbar") { 60 } else { default_next })
            };
            dev.last_next = next;

            // Decide `sendUsage` with 30s cooldown per device (`DESIGN.md` §5.1).
            let rev_differs = pkt
                .usage_rev
                .as_deref()
                .filter(|s| !s.is_empty())
                .is_some_and(|rev| dev.stored_usage_rev.as_deref() != Some(rev));
            let fresh_stale = fresh_active && (dev.last_usage <= 0.0 || now - dev.last_usage > FRESH_USAGE_STALE_SECS);
            let send_usage = (rev_differs || fresh_stale) && (now - dev.last_send_usage_at >= SEND_USAGE_COOLDOWN_SECS);
            if send_usage {
                dev.last_send_usage_at = now;
            }

            // Throttle SQLite persistence: write only if new, metadata changed, or >= 60s elapsed (`DESIGN.md` §6.1).
            let persist_db = !dev.persisted || meta_changed || (now - dev.last_db_write >= DB_WRITE_INTERVAL_SECS);
            if persist_db {
                dev.persisted = true;
                dev.last_db_write = now;
            }

            (next, mode, send_usage, persist_db, dev.output_rate, dev.tool_rates.clone())
        };

        for (id, name, kind, tools) in events_to_push {
            self.push_event(now, &id, &name, kind, tools);
        }

        // Record speed sample in the 5-minute ring buffer.
        self.sample_seq += 1;
        self.samples.push_back(RateSample {
            seq: self.sample_seq,
            t: now,
            device: pkt.device_id,
            rate: sample_rate,
            tools: sample_tools,
        });
        while self.samples.len() > MAX_SAMPLES
            || self.samples.front().is_some_and(|s| now - s.t > SAMPLE_RETENTION_SECS)
        {
            self.samples.pop_front();
        }

        HeartbeatReply { next, mode, send_usage, persist_db }
    }

    /// Updates in-memory metadata when `POST /api/v1/usage` succeeds and increments `usageVersion`.
    #[allow(clippy::too_many_arguments)]
    pub fn on_usage(
        &mut self,
        device_id: &str,
        name: &str,
        os: &str,
        arch: &str,
        version: &str,
        usage_rev: Option<String>,
        today_window: Option<(Option<String>, f64)>,
        now: f64,
    ) {
        self.usage_version += 1;
        let default_next = self.heartbeat_secs;
        let dev = self.devices.entry(device_id.to_string()).or_insert_with(|| DeviceLive {
            id: device_id.to_string(),
            name: name.to_string(),
            os: os.to_string(),
            arch: arch.to_string(),
            version: version.to_string(),
            last_seen: now,
            last_usage: now,
            last_db_write: now,
            persisted: true,
            protocol_new: false,
            live_capable: false,
            live_reason: None,
            last_next: default_next,
            live_commanded: false,
            live_confirmed: false,
            state: "idle".to_string(),
            running_sessions: 0,
            active_tools: Vec::new(),
            output_rate: 0.0,
            tool_rates: BTreeMap::new(),
            today: None,
            today_at: 0.0,
            usage_today_day: None,
            usage_today_start: None,
            stored_usage_rev: None,
            last_send_usage_at: 0.0,
            was_online: true,
        });
        if !name.is_empty() {
            dev.name = name.to_string();
        }
        if !os.is_empty() {
            dev.os = os.to_string();
        }
        if !arch.is_empty() {
            dev.arch = arch.to_string();
        }
        if !version.is_empty() {
            dev.version = version.to_string();
        }
        dev.last_usage = now;
        dev.last_seen = dev.last_seen.max(now);
        dev.last_db_write = now;
        dev.persisted = true;
        if let Some(rev) = usage_rev.filter(|s| !s.is_empty()) {
            dev.stored_usage_rev = Some(rev);
        }
        if let Some((day, start)) = today_window
            && start.is_finite()
            && start > 0.0
        {
            dev.usage_today_day = day.filter(|d| !d.is_empty());
            dev.usage_today_start = Some(start);
        }
    }

    pub fn on_delete(&mut self, device_id: &str) {
        if self.devices.remove(device_id).is_some() {
            self.usage_version += 1;
        }
        self.watch_device_until.remove(device_id);
        self.samples.retain(|s| s.device != device_id);
        self.events.retain(|e| e.device != device_id);
    }

    /// Returns per-device online status & last seen time for `HubStore::snapshot` / `overview` overlay so
    /// per-device timeouts (`next * 3 + 5` vs legacy `300s`) are consistent across every endpoint.
    pub fn online_overlay(&self, now: f64) -> HashMap<String, (bool, f64, i64, f64)> {
        self.devices
            .values()
            .map(|d| (d.id.clone(), (Self::is_online(d, now), d.last_seen, d.running_sessions, d.output_rate)))
            .collect()
    }

    /// Builds the compact `GET /api/v1/status` payload (`DESIGN.md` §5.3).
    #[allow(clippy::too_many_arguments)]
    pub fn status(
        &mut self,
        watch: bool,
        fresh: bool,
        since: Option<u64>,
        device_filter: Option<&str>,
        can_delete: bool,
        auth_protected: bool,
        now: f64,
    ) -> Object {
        let filter = device_filter.map(str::trim).filter(|s| !s.is_empty() && *s != "all");

        if watch && self.live_interval_secs > 0 {
            if let Some(dev_id) = filter {
                self.watch_device_until.insert(dev_id.to_string(), now + WATCH_TTL_SECS);
            } else {
                self.watch_all_until = now + WATCH_TTL_SECS;
            }
        }
        if fresh {
            self.fresh_until = now + FRESH_TTL_SECS;
        }
        // Expire stale per-device watchers.
        self.watch_device_until.retain(|_, &mut until| until > now);
        self.sweep_offline_events(now);

        // Deterministic sort by LOWER(name), device_id (`HUB-19`) with short-id disambiguation (`HUB-21`).
        let mut sorted: Vec<&DeviceLive> = self.devices.values().collect();
        sorted.sort_by(|a, b| {
            a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()).then_with(|| a.id.cmp(&b.id))
        });

        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for d in &sorted {
            *name_counts.entry(d.name.to_ascii_lowercase()).or_default() += 1;
        }

        let zone = jiff::tz::TimeZone::system();
        let hub_today = local_day(now, &zone);

        let mut devices_json: Vec<Json> = Vec::with_capacity(sorted.len());
        for d in &sorted {
            let online = Self::is_online(d, now);
            let dup = name_counts.get(&d.name.to_ascii_lowercase()).copied().unwrap_or(0) > 1;
            let display_name = if dup {
                let short_id: String = d.id.chars().take(6).collect();
                format!("{} ({short_id})", d.name)
            } else {
                d.name.clone()
            };
            let wants = self.wants_live_for(&d.id, now);
            let (live_status, effective_reason) = if !d.protocol_new || d.live_reason.as_deref() == Some("swiftbar") {
                ("unsupported", d.live_reason.as_deref())
            } else if self.live_interval_secs == 0 {
                ("off", Some("hub_disabled"))
            } else if !d.live_capable {
                ("off", d.live_reason.as_deref().or(Some("disabled")))
            } else if !online {
                ("off", None)
            } else if wants {
                (if d.live_confirmed { "on" } else { "starting" }, None)
            } else {
                ("standby", None)
            };

            let mut obj = object! {
                "id" => d.id.as_str(),
                "name" => display_name,
                "os" => d.os.as_str(),
                "arch" => d.arch.as_str(),
                "version" => d.version.as_str(),
                "online" => online,
                "lastSeen" => d.last_seen,
                "lastUsage" => d.last_usage,
                "state" => if online { d.state.as_str() } else { "idle" },
                "runningSessions" => if online { d.running_sessions } else { 0 },
                "activeTools" => if online {
                    Json::Array(d.active_tools.iter().map(|s| Json::from(s.as_str())).collect())
                } else {
                    Json::Array(vec![])
                },
                "outputRate" => if online { d.output_rate } else { 0.0 },
                "live" => live_status,
                "next" => d.last_next as i64,
            };
            if let Some(reason) = effective_reason {
                obj.insert("liveReason", reason);
            }
            if let Some(today) = &d.today
                && !today.day.is_empty()
            {
                let effective_start = today.start.or_else(|| {
                    let s = d.usage_today_start?;
                    match d.usage_today_day.as_deref() {
                        Some(usage_day) => (usage_day == today.day).then_some(s),
                        None => (d.today_at >= s - 600.0 && d.today_at < s + 86400.0).then_some(s),
                    }
                });
                let mut check = object! { "day" => today.day.as_str() };
                if let Some(s) = effective_start {
                    check.insert("start", s);
                }
                let recorded_at = if d.today_at > 0.0 { d.today_at } else { d.last_seen };
                if range_is_fresh(&check, "today", recorded_at, now) {
                    let mut t = object! {
                        "day" => today.day.as_str(),
                        "tokens" => today.tokens,
                        "outputTokens" => today.output_tokens,
                        "requests" => today.requests,
                    };
                    if let Some(s) = effective_start {
                        t.insert("start", s);
                    }
                    if let Some(cost) = today.cost_usd {
                        t.insert("costUsd", cost);
                    }
                    obj.insert("today", t);
                }
            }
            devices_json.push(obj.into());
        }

        let mut out = object! {
            "now" => now,
            "today" => hub_today,
            "usageVersion" => self.usage_version as i64,
            "heartbeat" => self.heartbeat_secs as i64,
            "liveInterval" => self.live_interval_secs as i64,
            "hubCanDelete" => can_delete,
            "hubAuthProtected" => auth_protected,
            "devices" => Json::Array(devices_json),
        };

        if watch {
            let min_seq = since.unwrap_or(0);
            let points: Vec<Json> = self
                .samples
                .iter()
                .filter(|s| s.seq > min_seq && now - s.t <= SAMPLE_RETENTION_SECS)
                .filter(|s| filter.is_none_or(|f| f == s.device))
                .map(|s| {
                    let mut tools_obj = Object::new();
                    for (k, &v) in &s.tools {
                        tools_obj.insert(k.as_str(), v);
                    }
                    object! {
                        "t" => s.t,
                        "device" => s.device.as_str(),
                        "rate" => s.rate,
                        "tools" => tools_obj,
                    }
                    .into()
                })
                .collect();
            out.insert(
                "samples",
                object! {
                    "seq" => self.sample_seq as i64,
                    "points" => Json::Array(points),
                },
            );

            let events_json: Vec<Json> = self
                .events
                .iter()
                .filter(|e| e.seq > min_seq && filter.is_none_or(|f| f == e.device))
                .map(|e| {
                    object! {
                        "seq" => e.seq as i64,
                        "t" => e.t,
                        "device" => e.device.as_str(),
                        "name" => e.name.as_str(),
                        "kind" => e.kind,
                        "tools" => Json::Array(e.tools.iter().map(|s| Json::from(s.as_str())).collect()),
                    }
                    .into()
                })
                .collect();
            out.insert("events", Json::Array(events_json));
        }

        out
    }
}
