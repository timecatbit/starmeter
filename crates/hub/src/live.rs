//! In-memory live status, adaptive heartbeat pacing, 5-minute speed history, and recent activity events
//! for Starmeter Hub (`crates/hub/DESIGN.md` §5, §6.1).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_LIVE_EPOCH: AtomicU64 = AtomicU64::new(1);

use starmeter_core::devices::{calendar_range_validity_in_zone, is_safe_device_id, range_is_fresh, today_window_end};
use starmeter_core::json::{Json, Object};
use starmeter_core::object;
use starmeter_core::tally::local_day;
use starmeter_core::time::days_from_civil;

pub const LEGACY_ONLINE_TIMEOUT_SECS: f64 = 300.0;
/// SwiftBar reports only when its plugin refreshes in the background: at least every 180 s on power and 300 s on
/// battery, which at a refresh a minute comes to about 240 s and 360 s. Its 60 s pace times three would call it offline
/// for part of every cycle (UX-5).
pub const SWIFTBAR_ONLINE_TIMEOUT_SECS: f64 = 420.0;
const WATCH_TTL_SECS: f64 = 20.0;
const FRESH_TTL_SECS: f64 = 20.0;
const SEND_USAGE_COOLDOWN_SECS: f64 = 30.0;
/// A page opened (`fresh=1`) asks a device whose usage is a minute old to upload it again; however many visits ask, a
/// device does so at most once in five minutes. The board is open to anyone, and each visit could ask (UX-30).
const FRESH_SEND_COOLDOWN_SECS: f64 = 300.0;
const FRESH_USAGE_STALE_SECS: f64 = 60.0;
/// While a live-capable primary reporter (standalone app / CLI agent) has heartbeated recently, ignore co-installed
/// SwiftBar heartbeats for the same device so SwiftBar never downgrades live mode.
const SWIFTBAR_YIELD_SECS: f64 = 90.0;
/// Persist normal-mode heartbeats at most every 26s during steady state (<= 2 writes per 50s, < 35s online timeout).
const DB_WRITE_INTERVAL_SECS: f64 = 26.0;
const SAMPLE_RETENTION_SECS: f64 = 300.0;
const MAX_SAMPLES: usize = 20_000;
const MAX_EVENTS: usize = 30;
const MAX_WATCH_DEVICES: usize = 512;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TodaySummary {
    pub day: String,
    pub start: Option<f64>,
    pub day_end: Option<f64>,
    pub tz: Option<String>,
    pub tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: Option<f64>,
    pub requests: i64,
}

impl TodaySummary {
    pub fn to_json(&self) -> Object {
        let mut obj = object! {
            "day" => self.day.as_str(),
            "tokens" => self.tokens,
            "outputTokens" => self.output_tokens,
            "requests" => self.requests,
        };
        if let Some(s) = self.start.filter(|v| v.is_finite() && *v > 0.0) {
            obj.insert("start", s);
        }
        if let Some(e) = self.day_end.filter(|v| v.is_finite() && *v > 0.0) {
            obj.insert("dayEnd", e);
        }
        if let Some(tz) = self.tz.as_deref().filter(|s| !s.is_empty()) {
            obj.insert("tz", tz);
        }
        if let Some(cost) = self.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
            obj.insert("costUsd", cost);
        }
        obj
    }

    pub fn from_json(obj: &Object) -> Option<Self> {
        let day = obj.get("day").and_then(Json::as_str).unwrap_or("").trim().chars().take(16).collect::<String>();
        let start = obj.get("start").and_then(Json::number).filter(|s| s.is_finite() && *s > 0.0);
        let tz = obj
            .get("tz")
            .or_else(|| obj.get("timezone"))
            .and_then(Json::as_str)
            .map(|s| s.trim().chars().take(64).collect::<String>())
            .filter(|s| !s.is_empty());
        let day_end = obj
            .get("dayEnd")
            .and_then(Json::number)
            .filter(|e| e.is_finite() && *e > 0.0)
            .or_else(|| start.map(|s| today_window_end(obj, s)));
        if day.is_empty() && start.is_none() {
            return None;
        }
        Some(Self {
            day,
            start,
            day_end,
            tz,
            tokens: obj.get("tokens").and_then(Json::integer).unwrap_or(0).max(0),
            output_tokens: obj.get("outputTokens").and_then(Json::integer).unwrap_or(0).max(0),
            cost_usd: obj.get("costUsd").and_then(Json::number).filter(|c| c.is_finite() && *c >= 0.0),
            requests: obj.get("requests").and_then(Json::integer).unwrap_or(0).max(0),
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct UsageTodayWindow {
    pub day: Option<String>,
    pub start: Option<f64>,
    pub day_end: Option<f64>,
    pub tz: Option<String>,
    pub summary: Option<TodaySummary>,
    /// Measurement timestamp of the usage snapshot (`ranges.today.end` or `payload.updatedAt`), for `HUB-LIVE-SAMPLE-1`.
    pub sample_at: Option<f64>,
}

/// Compact heartbeat-owned live state persisted to SQLite (`HUB-LIVE-RESTART-1`, `HUB-LIVE-WRITE-1`).
/// Kept strictly disjoint from usage-owned fields so concurrent heartbeat and usage writes never clobber each other.
#[derive(Clone, Debug, Default)]
pub struct HeartbeatPersist {
    pub protocol_new: bool,
    pub live_capable: bool,
    pub live_reason: Option<String>,
    pub last_next: u64,
    pub today: Option<TodaySummary>,
    pub today_at: f64,
    pub today_sample_at: f64,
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
    pub today_outputs: BTreeMap<String, i64>,
    pub today_sample_at: Option<f64>,
    pub today_cached: bool,
    pub sent_at: Option<f64>,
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
    pub protocol_new: bool,
    pub live_capable: bool,
    pub live_reason: Option<String>,
    pub last_next: Option<u64>,
    pub today: Option<TodaySummary>,
    pub today_at: f64,
    pub today_sample_at: f64,
    pub usage_today_day: Option<String>,
    pub usage_today_start: Option<f64>,
    pub usage_today_end: Option<f64>,
    pub usage_today_tz: Option<String>,
    pub usage_today: Option<TodaySummary>,
    pub usage_today_at: f64,
    pub usage_sample_at: f64,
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
    today_sample_at: f64,
    today_sample_at_hub: f64,
    usage_today_day: Option<String>,
    usage_today_start: Option<f64>,
    usage_today_end: Option<f64>,
    usage_today_tz: Option<String>,
    usage_today: Option<TodaySummary>,
    usage_today_at: f64,
    usage_sample_at: f64,
    stored_usage_rev: Option<String>,
    last_send_usage_at: f64,
    last_primary_heartbeat: f64,
    was_online: bool,
    online_gen: u64,
    online_since: f64,
    offline_at: Option<f64>,
    prev_session_last_sample_at: Option<f64>,
    clock_skew: Option<f64>,
}

#[derive(Clone, Debug)]
struct RateSample {
    seq: u64,
    t: f64,
    sample_at: Option<f64>,
    sample_at_hub: Option<f64>,
    sample_skew: Option<f64>,
    coarse: bool,
    online_gen: u64,
    explicit_pre_session: bool,
    device: String,
    rate: f64,
    tools: BTreeMap<String, f64>,
    output: Option<i64>,
    outputs: BTreeMap<String, i64>,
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
    epoch: String,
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
    /// Each device's newest heartbeat, by a token, and whether the Hub is holding it for 实时 (`wait`). Only the newest
    /// may be held, so a device holds one at most: a newer heartbeat (a retry after a proxy gave up, a restarted
    /// reporter) or a removal answers an older one at once instead of leaving it held until its time is up (R15-15).
    beats: HashMap<String, (u64, bool)>,
    beat_seq: u64,
}

fn resolve_day_end(start: f64, day_end: Option<f64>, tz: Option<&str>) -> f64 {
    let mut probe = Object::new();
    if let Some(e) = day_end.filter(|v| v.is_finite() && *v > start) {
        probe.insert("dayEnd", e);
    }
    if let Some(z) = tz.filter(|s| !s.is_empty()) {
        probe.insert("tz", z);
    }
    today_window_end(&probe, start)
}

fn clamp_sample_at(sample_at: Option<f64>, fallback: f64) -> f64 {
    match sample_at.filter(|v| v.is_finite() && *v > 0.0) {
        Some(ts) if ts <= fallback + 600.0 => ts,
        _ => fallback,
    }
}

fn parse_civil_utc_midnight(day: &str) -> Option<f64> {
    let mut parts = day.trim().split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((days_from_civil(y, m, d) * 86400) as f64)
}

/// Checks whether two today windows represent the same local calendar day (so older retransmissions don't regress counts).
pub fn same_local_day_window(
    day_a: Option<&str>,
    start_a: Option<f64>,
    day_b: Option<&str>,
    start_b: Option<f64>,
) -> bool {
    if let (Some(sa), Some(sb)) = (start_a, start_b) {
        return (sa - sb).abs() <= 60.0;
    }
    if let (Some(da), Some(db)) = (day_a.filter(|s| !s.is_empty()), day_b.filter(|s| !s.is_empty())) {
        return da == db;
    }
    false
}

/// Resolves the device's current local calendar day and `[start, dayEnd)` bounds at `now` from its known IANA timezone
/// or inferred fixed UTC offset from `(usage_today_day, usage_today_start)` (`HUB-LIVE-DAY-1`).
fn known_device_today_at(d: &DeviceLive, now: f64) -> Option<(String, f64, f64)> {
    let tz_name = d.usage_today_tz.as_deref().or_else(|| d.today.as_ref().and_then(|t| t.tz.as_deref()));
    if let Some(name) = tz_name
        && let Ok(zone) = jiff::tz::TimeZone::get(name.trim())
    {
        let day = local_day(now, &zone);
        let (start, _) = starmeter_core::range_usage::range_bounds("today", now, &zone);
        let (vf, vu) = calendar_range_validity_in_zone("today", start, &zone);
        return Some((day, vf, vu));
    }
    if let (Some(u_day), Some(u_start)) = (d.usage_today_day.as_deref(), d.usage_today_start)
        && let Some(utc_mid) = parse_civil_utc_midnight(u_day)
    {
        let offset = utc_mid - u_start;
        if (-43_200.0..=50_400.0).contains(&offset) {
            let local_secs = (now + offset).floor() as i64;
            let local_days = local_secs.div_euclid(86400);
            let (y, m, day_num) = starmeter_core::py::civil_from_days(local_days);
            let day = format!("{y:04}-{m:02}-{day_num:02}");
            let start = (local_days * 86400) as f64 - offset;
            return Some((day, start, start + 86400.0));
        }
    }
    None
}

impl LiveState {
    pub fn new(heartbeat_secs: u64, live_interval_secs: u64, seeds: Vec<DeviceSeed>) -> Self {
        let mut devices = HashMap::new();
        for seed in seeds {
            let is_primary = seed.protocol_new && seed.live_reason.as_deref() != Some("swiftbar");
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
                    protocol_new: seed.protocol_new,
                    live_capable: seed.live_capable,
                    live_reason: seed.live_reason,
                    last_next: seed.last_next.unwrap_or(heartbeat_secs).max(1),
                    live_commanded: false,
                    live_confirmed: false,
                    state,
                    running_sessions: seed.running_sessions,
                    active_tools: seed.active_tools,
                    output_rate: seed.output_rate,
                    tool_rates: BTreeMap::new(),
                    today: seed.today,
                    today_at: seed.today_at,
                    today_sample_at: if seed.today_sample_at > 0.0 { seed.today_sample_at } else { seed.today_at },
                    today_sample_at_hub: if seed.today_at > 0.0 { seed.today_at } else { seed.today_sample_at },
                    usage_today_day: seed.usage_today_day,
                    usage_today_start: seed.usage_today_start,
                    usage_today_end: seed.usage_today_end,
                    usage_today_tz: seed.usage_today_tz,
                    usage_today: seed.usage_today,
                    usage_today_at: seed.usage_today_at,
                    usage_sample_at: if seed.usage_sample_at > 0.0 {
                        seed.usage_sample_at
                    } else {
                        seed.usage_today_at
                    },
                    stored_usage_rev: None,
                    last_send_usage_at: 0.0,
                    last_primary_heartbeat: if is_primary { seed.last_heartbeat } else { 0.0 },
                    was_online: false,
                    online_gen: if seed.last_heartbeat > 0.0 { 1 } else { 0 },
                    online_since: seed.last_heartbeat,
                    offline_at: None,
                    prev_session_last_sample_at: None,
                    clock_skew: None,
                },
            );
        }
        // Devices online when the Hub stopped are online still: their first heartbeat after a restart isn't 上线, and
        // one that never comes back is said to go offline (UX-26).
        let boot = starmeter_core::runtime::now();
        for dev in devices.values_mut() {
            dev.was_online = Self::is_online(dev, boot);
        }
        let seq = NEXT_LIVE_EPOCH.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let epoch = format!("{nanos:x}-{:x}-{seq:x}", std::process::id());
        Self {
            epoch,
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
            beats: HashMap::new(),
            beat_seq: 0,
        }
    }

    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    pub fn usage_version(&self) -> u64 {
        self.usage_version
    }

    /// A device can cross midnight partway through a UTC hour without uploading again.
    /// Also recheck reinstall deduplication when one of a pair sharing name/OS/arch
    /// changes connectivity. Ordinary online transitions only need the small status poll.
    pub fn statistics_tag(&self, now: f64) -> String {
        let second = now as i64;
        let mut boundary = second.div_euclid(3600) * 3600;
        let mut first = HashMap::new();
        let mut shared = Vec::new();
        for d in self.devices.values().filter(|d| d.last_usage > 0.0) {
            if let Some(end) = d.usage_today_end.or(d.usage_today_start).filter(|end| *end > 0.0) {
                // Use the actual reported end (including DST); keep subsequent day
                // boundaries for yesterday and rolling windows on a sleeping device.
                let midnight = second - (second - end as i64).rem_euclid(86_400);
                boundary = boundary.max(midnight);
            }
            let key = (crate::store::name_key(&d.name), &d.os, &d.arch);
            use std::collections::hash_map::Entry;
            let previous = match first.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(Some(d));
                    continue;
                }
                Entry::Occupied(mut slot) => slot.get_mut().take(),
            };
            if let Some(p) = previous
                && Self::is_online(p, now)
            {
                shared.push(p.id.as_str());
            }
            if Self::is_online(d, now) {
                shared.push(d.id.as_str());
            }
        }
        if shared.is_empty() {
            boundary.to_string()
        } else {
            format!("{boundary}-{}", crate::store::online_ids_tag(shared))
        }
    }

    /// Returns heartbeat-owned live fields for atomic merge into SQLite `devices.live_json` (`HUB-LIVE-WRITE-1`).
    pub fn heartbeat_persist(&self, device_id: &str) -> HeartbeatPersist {
        let Some(d) = self.devices.get(device_id) else {
            return HeartbeatPersist::default();
        };
        HeartbeatPersist {
            protocol_new: d.protocol_new,
            live_capable: d.live_capable,
            live_reason: d.live_reason.clone(),
            last_next: d.last_next,
            today: d.today.clone(),
            today_at: d.today_at,
            today_sample_at: d.today_sample_at,
        }
    }

    fn is_online(dev: &DeviceLive, now: f64) -> bool {
        if dev.last_seen <= 0.0 {
            return false;
        }
        (now - dev.last_seen) <= Self::online_timeout(dev)
    }

    /// How long after its last report a device counts as online.
    fn online_timeout(dev: &DeviceLive) -> f64 {
        if dev.live_reason.as_deref() == Some("swiftbar") {
            SWIFTBAR_ONLINE_TIMEOUT_SECS
        } else if dev.protocol_new {
            (dev.last_next.max(1) as f64) * 3.0 + 5.0
        } else {
            LEGACY_ONLINE_TIMEOUT_SECS
        }
    }

    /// Whether a device's heartbeat may be held until someone watches it (`wait`): it can go live and the Hub has
    /// live on. A SwiftBar device, one that refused live or an older one is answered at once.
    pub fn can_hold(&self, device_id: &str) -> bool {
        self.live_interval_secs > 0
            && self
                .devices
                .get(device_id)
                .is_some_and(|d| d.live_capable && d.live_reason.as_deref() != Some("swiftbar"))
    }

    /// A held heartbeat's device that someone has since begun watching: told to go live now, not at its next
    /// heartbeat up to 10 s later (用户：感觉10多秒钟才能连接上设备). None while nobody wants it live.
    pub fn live_now(&mut self, device_id: &str, now: f64) -> Option<HeartbeatReply> {
        if !self.wants_live_for(device_id, now) || !self.can_hold(device_id) {
            return None;
        }
        let dev = self.devices.get_mut(device_id)?;
        // Already told to go live, and maybe already reporting live: a confirmation is not taken back (R15-15).
        dev.live_commanded = true;
        // The device counts `next` from when it sent the held heartbeat, so after a hold of more than a second its
        // first live heartbeat goes at once; that one sets the live pace. Until it comes, the device keeps the pace it
        // was last given: the live pace's shorter timeout, counted from the held heartbeat up to 19 s back, had it
        // look offline the moment it was released, or while its first live read took a few seconds (R15-04).
        Some(HeartbeatReply { next: 1, mode: "live", send_usage: false, persist_db: false })
    }

    /// A heartbeat from the device has come in: it is now the only one of the device's that may be held. Gives its
    /// token, and whether an older one was being held, which the caller then wakes to answer.
    pub fn newest_beat(&mut self, device_id: &str) -> (u64, bool) {
        self.beat_seq += 1;
        let released = self.beats.insert(device_id.to_string(), (self.beat_seq, false)).is_some_and(|(_, held)| held);
        (self.beat_seq, released)
    }

    /// Starts holding the heartbeat with this token: not when a newer one of the device's has come in since, the device
    /// can't be held, or the Hub already holds `max`.
    pub fn begin_hold(&mut self, device_id: &str, token: u64, max: usize) -> bool {
        if !self.can_hold(device_id)
            || self.beats.get(device_id) != Some(&(token, false))
            || self.beats.values().filter(|(_, held)| *held).count() >= max
        {
            return false;
        }
        self.beats.insert(device_id.to_string(), (token, true));
        true
    }

    /// Whether this heartbeat is still held: a newer heartbeat of the device's, or its removal, ends the hold.
    pub fn holding(&self, device_id: &str, token: u64) -> bool {
        self.beats.get(device_id) == Some(&(token, true))
    }

    pub fn end_hold(&mut self, device_id: &str, token: u64) {
        if self.holding(device_id, token) {
            self.beats.insert(device_id.to_string(), (token, false));
        }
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
        // Dated when the device went quiet past its pace, not when someone next read the status: hours later when
        // nobody was watching (UX-26).
        let mut went_offline: Vec<(String, String, f64)> = Vec::new();
        for dev in self.devices.values_mut() {
            let online = Self::is_online(dev, now);
            if dev.was_online && !online {
                dev.was_online = false;
                dev.live_commanded = false;
                dev.live_confirmed = false;
                dev.offline_at = Some(now);
                if dev.today_sample_at > 0.0 {
                    dev.prev_session_last_sample_at = Some(dev.today_sample_at);
                }
                went_offline.push((
                    dev.id.clone(),
                    dev.name.clone(),
                    (dev.last_seen + Self::online_timeout(dev)).min(now),
                ));
            }
        }
        for (id, name, at) in went_offline {
            self.push_event(at, &id, &name, "offline", Vec::new());
        }
    }

    /// Processes a heartbeat, updates in-memory state + ring buffers, and returns pacing instructions and whether
    /// SQLite should be written (`DESIGN.md` §5.1, §6.1, `HUB-LIVE-RESTART-1`, `HUB-LIVE-SAMPLE-1`).
    pub fn on_heartbeat(&mut self, pkt: HeartbeatPacket, now: f64) -> HeartbeatReply {
        let is_new_protocol = pkt.live.is_some();
        let live_capable = pkt.live == Some(true);
        let incoming_swiftbar = pkt.live_reason.as_deref() == Some("swiftbar");
        if incoming_swiftbar
            && self.devices.get(&pkt.device_id).is_some_and(|dev| {
                dev.last_primary_heartbeat > 0.0
                    && (-5.0..SWIFTBAR_YIELD_SECS).contains(&(now - dev.last_primary_heartbeat))
            })
        {
            return HeartbeatReply { next: 60, mode: "normal", send_usage: false, persist_db: false };
        }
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

        let (
            next,
            mode,
            send_usage,
            persist_db,
            sample_rate,
            sample_tools,
            sample_output,
            sample_outputs,
            sample_ts,
            sample_at_hub,
            sample_skew,
            sample_coarse,
            sample_gen,
            sample_explicit_pre_session,
        ) = {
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
                today_sample_at: 0.0,
                today_sample_at_hub: 0.0,
                usage_today_day: None,
                usage_today_start: None,
                usage_today_end: None,
                usage_today_tz: None,
                usage_today: None,
                usage_today_at: 0.0,
                usage_sample_at: 0.0,
                stored_usage_rev: None,
                last_send_usage_at: 0.0,
                last_primary_heartbeat: 0.0,
                was_online: false,
                online_gen: 0,
                online_since: 0.0,
                offline_at: None,
                prev_session_last_sample_at: None,
                clock_skew: None,
            });

            let prev_online = dev.was_online && Self::is_online(dev, now);
            let prev_state = dev.state.clone();
            let prev_protocol = dev.protocol_new;
            let prev_capable = dev.live_capable;
            let prev_reason = dev.live_reason.clone();
            let prev_next = dev.last_next;
            let prev_today = dev.today.clone();
            let prev_today_sample_at = dev.today_sample_at;
            if !prev_online {
                if dev.was_online {
                    // Device timed out before `sweep_offline_events` ran; close out the prior online session cleanly.
                    dev.live_commanded = false;
                    dev.live_confirmed = false;
                    if dev.last_seen > 0.0 {
                        dev.offline_at = Some(dev.last_seen);
                    }
                    if dev.today_sample_at > 0.0 {
                        dev.prev_session_last_sample_at = Some(dev.today_sample_at);
                    }
                }
                dev.online_gen = dev.online_gen.saturating_add(1);
                dev.online_since = now;
            }
            let incoming_sent_at = pkt.sent_at.filter(|v| v.is_finite() && *v > 0.0);
            let raw_sample_at = pkt.today_sample_at.filter(|v| v.is_finite() && *v > 0.0);
            let same_day_incoming = pkt.today.as_ref().is_some_and(|t| {
                dev.today.as_ref().is_some_and(|cur| {
                    same_local_day_window(Some(cur.day.as_str()), cur.start, Some(t.day.as_str()), t.start)
                })
            });
            let output_regressed = same_day_incoming
                && pkt
                    .today
                    .as_ref()
                    .zip(dev.today.as_ref())
                    .is_some_and(|(t, cur)| t.output_tokens < cur.output_tokens || t.tokens < cur.tokens);
            if let Some(sent_at) = incoming_sent_at {
                let obs_skew = sent_at - now;
                let delayed_reordered = dev.clock_skew.is_some_and(|prev| obs_skew < prev - 2.0) && output_regressed;
                if !delayed_reordered {
                    dev.clock_skew = Some(obs_skew);
                }
            }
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
            if is_new_protocol && !incoming_swiftbar {
                dev.last_primary_heartbeat = now;
            }
            dev.last_seen = now;
            dev.was_online = true;
            dev.running_sessions = pkt.running_sessions.max(0);
            dev.output_rate = if pkt.output_rate.is_finite() { pkt.output_rate.max(0.0) } else { 0.0 };
            dev.active_tools = pkt.active_tools;
            dev.tool_rates = pkt.tool_rates;

            // Decide pacing mode (`DESIGN.md` §5.1) before reading `was_live_confirmed` for clock skew learning.
            let was_live_confirmed = dev.live_confirmed;
            let (mode, next) = if live_capable && wants_live {
                if dev.live_commanded {
                    dev.live_confirmed = true;
                } else {
                    dev.live_commanded = true;
                }
                ("live", live_interval)
            } else {
                dev.live_commanded = false;
                dev.live_confirmed = false;
                ("normal", if dev.live_reason.as_deref() == Some("swiftbar") { 60 } else { default_next })
            };
            dev.last_next = next;

            let mut sample_output: Option<i64> = None;
            let mut sample_outputs: BTreeMap<String, i64> = BTreeMap::new();
            let mut sample_at_hub_override: Option<f64> = None;
            let mut sample_skew_snapshot: Option<f64> = None;
            let mut explicit_pre_session = false;
            if let Some(today) = pkt.today {
                let (sample_at, hub_sa, skew_snap, exp_pre, force_hub_at) = if let Some(sent_at) = incoming_sent_at {
                    let skew = dev.clock_skew.unwrap_or(sent_at - now);
                    if let Some(raw_sa) = raw_sample_at {
                        if raw_sa > sent_at + 60.0 {
                            (now, now, None, pkt.today_cached, true)
                        } else {
                            let sample_age = (sent_at - raw_sa).max(0.0);
                            let hub_ts = raw_sa - skew;
                            let session_age = (now - dev.online_since).max(0.0);
                            let pre = pkt.today_cached || sample_age > session_age + 2.0;
                            (raw_sa, hub_ts, Some(skew), pre, true)
                        }
                    } else {
                        (now, now, None, pkt.today_cached, true)
                    }
                } else {
                    match raw_sample_at {
                        Some(raw_sa) if (raw_sa - now).abs() <= 600.0 => {
                            if was_live_confirmed && !pkt.today_cached && raw_sa > prev_today_sample_at + 1e-3 {
                                let obs = raw_sa - now;
                                dev.clock_skew = Some(match dev.clock_skew {
                                    Some(cur) if (cur - obs).abs() <= 10.0 => cur * 0.7 + obs * 0.3,
                                    _ => obs,
                                });
                            }
                            let skew = dev.clock_skew;
                            let hub_ts = raw_sa - skew.unwrap_or(0.0);
                            let at_or_before_prev =
                                dev.prev_session_last_sample_at.is_some_and(|prev| raw_sa <= prev + 1e-3);
                            (raw_sa, hub_ts, skew, pkt.today_cached || at_or_before_prev, false)
                        }
                        _ => (now, now, None, pkt.today_cached, true),
                    }
                };
                let older_same_day = dev.today.as_ref().is_some_and(|cur| {
                    if !same_local_day_window(Some(cur.day.as_str()), cur.start, Some(today.day.as_str()), today.start)
                    {
                        return false;
                    }
                    if dev.today_sample_at_hub > 0.0
                        && (incoming_sent_at.is_some() || force_hub_at || dev.clock_skew.is_some())
                    {
                        hub_sa < dev.today_sample_at_hub - 1e-3
                    } else {
                        sample_at < dev.today_sample_at - 1e-3
                    }
                });
                if !older_same_day {
                    sample_output = Some(today.output_tokens);
                    sample_outputs = pkt.today_outputs;
                    dev.today = Some(today);
                    dev.today_at = now;
                    dev.today_sample_at = sample_at;
                    dev.today_sample_at_hub = hub_sa;
                    sample_at_hub_override = force_hub_at.then_some(hub_sa);
                    sample_skew_snapshot = skew_snap;
                    explicit_pre_session = exp_pre;
                }
            }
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

            // Decide `sendUsage` with 30s cooldown per device (`DESIGN.md` §5.1).
            let rev_differs = pkt
                .usage_rev
                .as_deref()
                .filter(|s| !s.is_empty())
                .is_some_and(|rev| dev.stored_usage_rev.as_deref() != Some(rev));
            let fresh_stale = fresh_active && (dev.last_usage <= 0.0 || now - dev.last_usage > FRESH_USAGE_STALE_SECS);
            let since_sent = now - dev.last_send_usage_at;
            let send_usage = (rev_differs && since_sent >= SEND_USAGE_COOLDOWN_SECS)
                || (fresh_stale && since_sent >= FRESH_SEND_COOLDOWN_SECS);
            if send_usage {
                dev.last_send_usage_at = now;
            }

            let protocol_changed = prev_protocol != dev.protocol_new
                || prev_capable != dev.live_capable
                || prev_reason != dev.live_reason
                || prev_next != dev.last_next;
            let today_changed = match (&prev_today, &dev.today) {
                (None, Some(_)) => true,
                (Some(a), Some(b)) => {
                    a.day != b.day
                        || a.start != b.start
                        || a.day_end != b.day_end
                        || a.tokens != b.tokens
                        || a.requests != b.requests
                        || a.cost_usd != b.cost_usd
                }
                _ => false,
            };

            // Adaptive SQLite persistence interval (`HUB-LIVE-RESTART-1`):
            // - In live mode (`next = 2s`, online timeout `11s`), persist every ~5s so an online live device never
            //   looks offline after an unexpected restart, and always persist when `today` counts advance.
            // - In normal mode (`next = 10s`, timeout `35s`), persist every 26s (<= 2 writes in 50s burst).
            let write_interval = if mode == "live" {
                ((next.max(1) * 3 + 5) as f64 * 0.45).clamp(4.0, DB_WRITE_INTERVAL_SECS)
            } else {
                DB_WRITE_INTERVAL_SECS
            };
            let persist_db = !dev.persisted
                || meta_changed
                || protocol_changed
                || today_changed
                || (now - dev.last_db_write >= write_interval);
            if persist_db {
                dev.persisted = true;
                dev.last_db_write = now;
            }

            let sample_ts =
                if sample_output.is_some() && dev.today_sample_at > 0.0 { Some(dev.today_sample_at) } else { None };
            let sample_coarse = !was_live_confirmed;

            (
                next,
                mode,
                send_usage,
                persist_db,
                dev.output_rate,
                dev.tool_rates.clone(),
                sample_output,
                sample_outputs,
                sample_ts,
                sample_at_hub_override,
                sample_skew_snapshot,
                sample_coarse,
                dev.online_gen,
                explicit_pre_session,
            )
        };

        for (id, name, kind, tools) in events_to_push {
            self.push_event(now, &id, &name, kind, tools);
        }

        // A heartbeat with no output counted and no speed (an old version, SwiftBar) gives the curve nothing: it was kept
        // as a sample at 0 all the same (UX-28).
        if sample_output.is_none() && sample_rate <= 0.0 {
            return HeartbeatReply { next, mode, send_usage, persist_db };
        }

        // Record speed + cumulative output sample in the 5-minute in-memory ring buffer (`HUB-CURVE-1`, `R13-3`).
        self.sample_seq += 1;
        self.samples.push_back(RateSample {
            seq: self.sample_seq,
            t: now,
            sample_at: sample_ts,
            sample_at_hub,
            sample_skew,
            coarse: sample_coarse,
            online_gen: sample_gen,
            explicit_pre_session: sample_explicit_pre_session,
            device: pkt.device_id,
            rate: sample_rate,
            tools: sample_tools,
            output: sample_output,
            outputs: sample_outputs,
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
        today_window: Option<UsageTodayWindow>,
        now: f64,
    ) {
        self.usage_version += 1;
        let default_next = self.heartbeat_secs;
        let (push_online, ev_name) = {
            let dev = self.devices.entry(device_id.to_string()).or_insert_with(|| DeviceLive {
                id: device_id.to_string(),
                name: name.to_string(),
                os: os.to_string(),
                arch: arch.to_string(),
                version: version.to_string(),
                last_seen: 0.0,
                last_usage: 0.0,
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
                today_sample_at: 0.0,
                today_sample_at_hub: 0.0,
                usage_today_day: None,
                usage_today_start: None,
                usage_today_end: None,
                usage_today_tz: None,
                usage_today: None,
                usage_today_at: 0.0,
                usage_sample_at: 0.0,
                stored_usage_rev: None,
                last_send_usage_at: 0.0,
                last_primary_heartbeat: 0.0,
                was_online: false,
                online_gen: 0,
                online_since: 0.0,
                offline_at: None,
                prev_session_last_sample_at: None,
                clock_skew: None,
            });
            // Check offline timeout BEFORE refreshing `last_seen` so a device reconnecting via `/usage` before its
            // first `/heartbeat` (when no browser polled `/status` during offline) still advances `online_gen`.
            let prev_online = dev.was_online && Self::is_online(dev, now);
            let mut push_online = false;
            if !prev_online {
                if dev.was_online {
                    dev.live_commanded = false;
                    dev.live_confirmed = false;
                    if dev.last_seen > 0.0 {
                        dev.offline_at = Some(dev.last_seen);
                    }
                    if dev.today_sample_at > 0.0 {
                        dev.prev_session_last_sample_at = Some(dev.today_sample_at);
                    }
                }
                dev.online_gen = dev.online_gen.saturating_add(1);
                dev.online_since = now;
                dev.was_online = true;
                push_online = true;
            }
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
            if let Some(win) = today_window {
                let new_sample_at = clamp_sample_at(win.sample_at, now);
                let new_day = win.day.filter(|d| !d.is_empty());
                let new_start = win.start.filter(|s| s.is_finite() && *s > 0.0);
                let new_end = win.day_end.filter(|e| e.is_finite() && *e > 0.0);
                let new_tz = win.tz.filter(|z| !z.is_empty());
                let same_day = same_local_day_window(
                    dev.usage_today_day.as_deref(),
                    dev.usage_today_start,
                    new_day.as_deref(),
                    new_start,
                );
                // Ignore retransmitted older snapshots for the same local day (`HUB-LIVE-SAMPLE-1`).
                if !(same_day && dev.usage_today.is_some() && new_sample_at < dev.usage_sample_at) {
                    dev.usage_today_day = new_day;
                    dev.usage_today_start = new_start;
                    dev.usage_today_end = new_end;
                    if new_tz.is_some() {
                        dev.usage_today_tz = new_tz;
                    }
                    dev.usage_today = win.summary;
                    dev.usage_today_at = now;
                    dev.usage_sample_at = new_sample_at;
                }
            }
            (push_online, dev.name.clone())
        };
        if push_online {
            self.push_event(now, device_id, &ev_name, "online", Vec::new());
        }
    }

    pub fn on_delete(&mut self, device_id: &str) {
        if self.devices.remove(device_id).is_some() {
            self.usage_version += 1;
        }
        self.watch_device_until.remove(device_id);
        self.beats.remove(device_id);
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

    /// Validates heartbeat `today` strictly using the device's local timezone / window (`HUB-LIVE-DAY-1`):
    /// - Delayed previous-day heartbeats never overwrite a newly started local day even when usage omits `day`.
    /// - New-day heartbeats arriving before the new day's usage upload are accepted immediately using the device's
    ///   known timezone / UTC offset instead of falling back to Hub's system date.
    fn fresh_heartbeat_today(d: &DeviceLive, now: f64) -> Option<(&TodaySummary, Option<f64>, Option<f64>)> {
        let today = d.today.as_ref()?;
        if today.day.is_empty() && today.start.is_none() {
            return None;
        }
        let recorded_at = if d.today_at > 0.0 { d.today_at } else { d.last_seen };

        if let Some(s) = today.start {
            if let Some(u_start) = d.usage_today_start
                && u_start > s + 3600.0
                && d.usage_sample_at >= d.today_sample_at
            {
                return None;
            }
            let end = resolve_day_end(s, today.day_end, today.tz.as_deref().or(d.usage_today_tz.as_deref()));
            let mut check = object! { "day" => today.day.as_str(), "start" => s, "dayEnd" => end };
            if let Some(tz) = today.tz.as_deref().or(d.usage_today_tz.as_deref()) {
                check.insert("tz", tz);
            }
            return range_is_fresh(&check, "today", recorded_at, now).then_some((today, Some(s), Some(end)));
        }

        // Heartbeat omitted `start`. First check if we know the device's local timezone (explicit IANA `tz` or
        // inferred fixed offset from `(usage_today_day, usage_today_start)`).
        if let Some((dev_day, dev_start, dev_end)) = known_device_today_at(d, now) {
            if today.day != dev_day {
                // Delayed previous-day (or mismatched-day) heartbeat: strictly reject regardless of receipt time!
                return None;
            }
            let check = object! { "day" => today.day.as_str(), "start" => dev_start, "dayEnd" => dev_end };
            return range_is_fresh(&check, "today", recorded_at, now).then_some((
                today,
                Some(dev_start),
                Some(dev_end),
            ));
        }

        // Device only supplied `usage_today_start` (without an IANA `tz` or valid fixed UTC offset).
        if let Some(u_start) = d.usage_today_start {
            let u_end = resolve_day_end(u_start, d.usage_today_end, None);
            if let Some(u_day) = d.usage_today_day.as_deref() {
                if u_day == today.day {
                    let check = object! { "day" => today.day.as_str(), "start" => u_start, "dayEnd" => u_end };
                    return range_is_fresh(&check, "today", recorded_at, now).then_some((
                        today,
                        Some(u_start),
                        Some(u_end),
                    ));
                }
                if u_day > today.day.as_str() {
                    return None;
                }
                if now < u_end {
                    return None;
                }
                let check = object! { "day" => today.day.as_str() };
                return range_is_fresh(&check, "today", recorded_at, now).then_some((today, None, None));
            }
            if recorded_at < u_start {
                // Heartbeat arrived before the device's new local midnight (zero 600s backward grace).
                return None;
            }
            if recorded_at < u_end {
                // Ensure the heartbeat's calendar day is plausible for `u_start` (valid UTC offset -12h..+14h).
                if let Some(utc_mid) = parse_civil_utc_midnight(&today.day) {
                    let implied_offset = utc_mid - u_start;
                    if !(-43_200.0..=50_400.0).contains(&implied_offset) {
                        return None;
                    }
                }
                let check = object! { "day" => today.day.as_str(), "start" => u_start, "dayEnd" => u_end };
                return range_is_fresh(&check, "today", recorded_at, now).then_some((
                    today,
                    Some(u_start),
                    Some(u_end),
                ));
            }
            // Heartbeat arrived after the older usage day ended.
            let check = object! { "day" => today.day.as_str() };
            return range_is_fresh(&check, "today", recorded_at, now).then_some((today, None, None));
        }

        // Pure legacy device with no usage window at all: validate by calendar day in Hub zone.
        let check = object! { "day" => today.day.as_str() };
        range_is_fresh(&check, "today", recorded_at, now).then_some((today, None, None))
    }

    /// Validates compact usage `today` summary using the exact same `range_is_fresh` rule as `store.rs`
    /// (`HUB-LIVE-RESTART-1`).
    fn fresh_usage_today(d: &DeviceLive, now: f64) -> Option<(&TodaySummary, Option<f64>, Option<f64>)> {
        let u = d.usage_today.as_ref()?;
        let recorded_at = d.usage_today_at.max(d.last_usage);
        if recorded_at <= 0.0 {
            return None;
        }
        let mut check = Object::new();
        if !u.day.is_empty() {
            check.insert("day", u.day.as_str());
        } else if let Some(day) = d.usage_today_day.as_deref() {
            check.insert("day", day);
        }
        let eff_start = u.start.or(d.usage_today_start);
        let eff_end = eff_start.map(|s| {
            resolve_day_end(s, u.day_end.or(d.usage_today_end), u.tz.as_deref().or(d.usage_today_tz.as_deref()))
        });
        if let Some(s) = eff_start {
            check.insert("start", s);
        }
        if let Some(e) = eff_end {
            check.insert("dayEnd", e);
        }
        if let Some(tz) = u.tz.as_deref().or(d.usage_today_tz.as_deref()) {
            check.insert("tz", tz);
        }
        range_is_fresh(&check, "today", recorded_at, now).then_some((u, eff_start, eff_end))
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

        // Expire stale per-device watchers before recording a new one (`R13-4`).
        self.watch_device_until.retain(|_, &mut until| until > now);
        if watch && self.live_interval_secs > 0 {
            if let Some(dev_id) = filter {
                // R13-4: only track known devices with safe IDs and cap map size to prevent unauthenticated memory DoS.
                if is_safe_device_id(dev_id)
                    && self.devices.contains_key(dev_id)
                    && (self.watch_device_until.contains_key(dev_id)
                        || self.watch_device_until.len() < MAX_WATCH_DEVICES)
                {
                    self.watch_device_until.insert(dev_id.to_string(), now + WATCH_TTL_SECS);
                }
            } else {
                self.watch_all_until = now + WATCH_TTL_SECS;
            }
        }
        if fresh {
            self.fresh_until = now + FRESH_TTL_SECS;
        }
        self.sweep_offline_events(now);

        // Deterministic sort by LOWER(name), device_id (`HUB-19`) with short-id disambiguation (`HUB-21`).
        let mut sorted: Vec<_> = self.devices.values().map(|d| (crate::store::name_key(&d.name), d)).collect();
        sorted.sort_unstable_by(|(name_a, a), (name_b, b)| name_a.cmp(name_b).then_with(|| a.id.cmp(&b.id)));

        let zone = jiff::tz::TimeZone::system();
        let hub_today = local_day(now, &zone);

        let mut devices_json: Vec<Json> = Vec::with_capacity(sorted.len());
        for (i, (name, d)) in sorted.iter().enumerate() {
            let online = Self::is_online(d, now);
            let dup = (i > 0 && sorted[i - 1].0 == *name) || sorted.get(i + 1).is_some_and(|(next, _)| next == name);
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
                "onlineGen" => d.online_gen as i64,
                "onlineSince" => d.online_since,
            };
            if let Some(off) = d.offline_at {
                obj.insert("offlineAt", off);
            }
            if let Some(skew) = d.clock_skew.filter(|s| s.is_finite() && s.abs() >= 1.0) {
                obj.insert("clockSkew", skew);
            }
            if let Some(reason) = effective_reason {
                obj.insert("liveReason", reason);
            }

            let hb_candidate = Self::fresh_heartbeat_today(d, now);
            let usage_candidate = Self::fresh_usage_today(d, now);
            // Compare measurement timestamps (`today_sample_at` vs `usage_sample_at`) so an older snapshot arriving
            // after a newer heartbeat never regresses today's counters (`HUB-LIVE-SAMPLE-1`).
            let chosen = match (hb_candidate, usage_candidate) {
                (Some(hb), Some(us)) => {
                    let hb_ts = if d.today_sample_at > 0.0 { d.today_sample_at } else { d.today_at };
                    let us_ts = if d.usage_sample_at > 0.0 { d.usage_sample_at } else { d.usage_today_at };
                    if hb_ts >= us_ts { Some(hb) } else { Some(us) }
                }
                (Some(hb), None) => Some(hb),
                (None, Some(us)) => Some(us),
                (None, None) => None,
            };
            if let Some((today, eff_start, eff_end)) = chosen {
                let day_str = if !today.day.is_empty() {
                    today.day.clone()
                } else if let Some((dev_day, _, _)) = known_device_today_at(d, now) {
                    dev_day
                } else {
                    hub_today.clone()
                };
                let mut t = object! {
                    "day" => day_str,
                    "tokens" => today.tokens,
                    "outputTokens" => today.output_tokens,
                    "requests" => today.requests,
                };
                if let Some(s) = eff_start {
                    t.insert("start", s);
                }
                if let Some(e) = eff_end {
                    t.insert("dayEnd", e);
                }
                if let Some(cost) = today.cost_usd {
                    t.insert("costUsd", cost);
                }
                obj.insert("today", t);
            }
            devices_json.push(obj.into());
        }

        let mut out = object! {
            "now" => now,
            "today" => hub_today,
            "usageVersion" => self.usage_version as i64,
            "statsTag" => self.statistics_tag(now),
            "heartbeat" => self.heartbeat_secs as i64,
            "liveInterval" => self.live_interval_secs as i64,
            "hubCanDelete" => can_delete,
            "hubAuthProtected" => auth_protected,
            // For the board to say when a device runs a newer Starmeter than this Hub.
            "hubVersion" => starmeter_core::VERSION,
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
                    let mut pt = object! {
                        "t" => s.t,
                        "device" => s.device.as_str(),
                        "rate" => s.rate,
                        "tools" => tools_obj,
                        "gen" => s.online_gen as i64,
                    };
                    let effective_hub_at = s.sample_at_hub.or_else(|| {
                        s.sample_at.map(|sa| {
                            let skew = s
                                .sample_skew
                                .or_else(|| self.devices.get(&s.device).and_then(|d| d.clock_skew))
                                .unwrap_or(0.0);
                            sa - skew
                        })
                    });
                    let effective_pre_session = s.explicit_pre_session
                        || self.devices.get(&s.device).is_some_and(|d| {
                            (s.online_gen > 0 && s.online_gen < d.online_gen)
                                || (s.online_gen == d.online_gen
                                    && effective_hub_at.is_some_and(|at| at + 2.0 < d.online_since))
                        });
                    if let Some(at) = effective_hub_at {
                        pt.insert("at", at);
                    }
                    if effective_pre_session {
                        pt.insert("preSession", true);
                    }
                    if let Some(sample_at) = s.sample_at {
                        pt.insert("sampleAt", sample_at);
                    }
                    if s.coarse {
                        pt.insert("coarse", true);
                    }
                    if let Some(output) = s.output {
                        pt.insert("output", output);
                    }
                    if !s.outputs.is_empty() {
                        let mut outputs_obj = Object::new();
                        for (k, &v) in &s.outputs {
                            outputs_obj.insert(k.as_str(), v);
                        }
                        pt.insert("outputs", outputs_obj);
                    }
                    pt.into()
                })
                .collect();
            out.insert(
                "samples",
                object! {
                    "epoch" => self.epoch.as_str(),
                    "seq" => self.sample_seq as i64,
                    "points" => Json::Array(points),
                },
            );

            let events: Vec<Json> = self
                .events
                .iter()
                .filter(|e| e.seq > min_seq)
                .filter(|e| filter.is_none_or(|f| f == e.device))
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
            out.insert("events", Json::Array(events));
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(id: &str, sample_at: f64, output_tokens: i64) -> HeartbeatPacket {
        let mut outputs = BTreeMap::new();
        outputs.insert("claude".to_string(), output_tokens);
        HeartbeatPacket {
            device_id: id.to_string(),
            name: id.to_string(),
            os: "macos".to_string(),
            arch: "aarch64".to_string(),
            version: "6.0.44".to_string(),
            state: Some("working".to_string()),
            running_sessions: 1,
            active_tools: vec!["claude".to_string()],
            output_rate: 100.0,
            tool_rates: BTreeMap::new(),
            today: Some(TodaySummary {
                day: "2026-12-06".to_string(),
                start: Some(1_764_950_400.0),
                day_end: Some(1_765_036_800.0),
                tz: Some("Asia/Shanghai".to_string()),
                tokens: output_tokens * 4,
                output_tokens,
                cost_usd: Some(0.5),
                requests: 5,
            }),
            today_outputs: outputs,
            today_sample_at: Some(sample_at),
            today_cached: false,
            sent_at: None,
            usage_rev: None,
            live: Some(true),
            live_reason: None,
        }
    }

    #[test]
    fn statistics_change_at_device_midnight_and_only_relevant_online_transitions() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let midnight = 1_765_000_000_i64.div_euclid(3600) as f64 * 3600.0 + 1800.0;
        let t = midnight - 600.0;
        let window =
            UsageTodayWindow { start: Some(midnight - 86400.0), day_end: Some(midnight), ..Default::default() };
        live.on_usage("id1", "Laptop", "macos", "arm64", "6", None, Some(window), t);
        let initial = live.statistics_tag(t);
        assert_eq!(initial, live.statistics_tag(midnight - 1.0));
        assert_ne!(initial, live.statistics_tag(midnight));
        assert_ne!(live.statistics_tag(midnight + 86399.0), live.statistics_tag(midnight + 86400.0));
        live.on_usage("id2", " laptop ", "macos", "arm64", "6", None, None, t);
        assert_ne!(live.statistics_tag(t), live.statistics_tag(midnight - 1.0));
        assert_eq!(live.statistics_tag(t + 0.1), live.statistics_tag(t + 1.0));
    }

    #[test]
    fn normal_and_first_live_heartbeats_are_marked_coarse_with_sample_at() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let t0 = 1_765_000_000.0;
        // Normal mode heartbeats carry sampleAt and coarse=true.
        live.on_heartbeat(packet("dev-1", t0, 1_000), t0 + 1.0);
        live.on_heartbeat(packet("dev-1", t0 + 30.0, 4_000), t0 + 31.0);
        // Watcher arrives (`watch=1`).
        let _ = live.status(true, false, None, None, false, false, t0 + 32.0);
        // Beat 3: Hub commands live (`live_commanded=true`, `live_confirmed=false`) -> still coarse.
        live.on_heartbeat(packet("dev-1", t0 + 30.0, 4_000), t0 + 41.0);
        // Beat 4: First live beat carrying delta since t0+30 (`was_live_confirmed=false` -> becomes true) -> still coarse.
        live.on_heartbeat(packet("dev-1", t0 + 43.0, 5_300), t0 + 43.0);
        // Beat 5: Second live beat (true 2s live delta, `was_live_confirmed=true`) -> NOT coarse!
        live.on_heartbeat(packet("dev-1", t0 + 45.0, 5_500), t0 + 45.0);

        let st = live.status(true, false, None, None, false, false, t0 + 45.5);
        let pts = st.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).expect("samples.points");
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[0].get("sampleAt").and_then(Json::number), Some(t0));
        assert_eq!(pts[0].get("coarse").and_then(Json::as_bool), Some(true));
        assert_eq!(pts[1].get("sampleAt").and_then(Json::number), Some(t0 + 30.0));
        assert_eq!(pts[1].get("coarse").and_then(Json::as_bool), Some(true));
        assert_eq!(pts[2].get("coarse").and_then(Json::as_bool), Some(true));
        assert_eq!(pts[3].get("coarse").and_then(Json::as_bool), Some(true));
        assert_eq!(pts[4].get("sampleAt").and_then(Json::number), Some(t0 + 45.0));
        assert_eq!(pts[4].get("coarse").and_then(Json::as_bool), None);
    }

    #[test]
    fn watch_device_filter_rejects_unknown_and_oversized_device_ids() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let t0 = 1_765_000_000.0;
        live.on_heartbeat(packet("dev-1", t0, 1_000), t0);

        let huge = "a".repeat(15_000);
        let _ = live.status(true, false, None, Some(&huge), false, false, t0 + 1.0);
        let _ = live.status(true, false, None, Some("unknown-device"), false, false, t0 + 1.0);
        let _ = live.status(true, false, None, Some("../escape"), false, false, t0 + 1.0);
        assert!(live.watch_device_until.is_empty(), "unknown or unsafe device IDs must not allocate watcher entries");

        let _ = live.status(true, false, None, Some("dev-1"), false, false, t0 + 2.0);
        assert_eq!(live.watch_device_until.len(), 1);
        assert!(live.watch_device_until.contains_key("dev-1"));
    }

    #[test]
    fn swiftbar_heartbeat_does_not_downgrade_active_primary_app_and_takes_over_after_timeout() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let t0 = 1_765_000_000.0;
        let _ = live.status(true, false, None, None, false, false, t0);
        live.on_heartbeat(packet("dev-1", t0, 1_000), t0 + 1.0);
        live.on_heartbeat(packet("dev-1", t0 + 3.0, 1_200), t0 + 3.0);

        let mut sb = packet("dev-1", t0 + 5.0, 1_200);
        sb.live = Some(false);
        sb.live_reason = Some("swiftbar".to_string());
        let ignored = live.on_heartbeat(sb.clone(), t0 + 5.0);
        assert_eq!(ignored.next, 60);
        assert!(!ignored.send_usage);
        assert!(!ignored.persist_db);

        let st = live.status(true, false, None, None, false, false, t0 + 6.0);
        let dev = st
            .get("devices")
            .and_then(Json::as_array)
            .and_then(|arr| arr.first())
            .and_then(Json::as_object)
            .expect("device entry");
        assert_eq!(dev.get("live").and_then(Json::as_str), Some("on"));
        assert_eq!(dev.get("liveReason").and_then(Json::as_str), None);

        // Once the desktop app stops reporting past SWIFTBAR_YIELD_SECS (90s), SwiftBar cleanly takes over.
        let taken_over = live.on_heartbeat(sb, t0 + 100.0);
        assert_eq!(taken_over.next, 60);
        let st_after = live.status(true, false, None, None, false, false, t0 + 101.0);
        let dev_after = st_after
            .get("devices")
            .and_then(Json::as_array)
            .and_then(|arr| arr.first())
            .and_then(Json::as_object)
            .expect("device entry");
        assert_eq!(dev_after.get("live").and_then(Json::as_str), Some("unsupported"));
        assert_eq!(dev_after.get("liveReason").and_then(Json::as_str), Some("swiftbar"));
    }

    #[test]
    fn swiftbar_stays_online_between_its_background_refreshes() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let t0 = 1_765_000_000.0;
        let mut sb = packet("bar-1", t0, 1_000);
        sb.live = Some(false);
        sb.live_reason = Some("swiftbar".to_string());
        live.on_heartbeat(sb, t0);
        let online = |live: &mut LiveState, at: f64| {
            let st = live.status(false, false, None, None, false, false, at);
            st.get("devices")
                .and_then(Json::as_array)
                .and_then(|arr| arr.first())
                .and_then(|d| d.get("online"))
                .and_then(Json::as_bool)
        };
        // On battery the plugin's next run comes about six minutes later.
        assert_eq!(online(&mut live, t0 + 360.0), Some(true));
        assert_eq!(online(&mut live, t0 + 430.0), Some(false));
    }

    #[test]
    fn only_a_devices_newest_heartbeat_is_held_and_a_late_release_keeps_its_live_confirmation() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let t0 = 1_765_000_000.0;
        for id in ["d0", "d1", "d2"] {
            live.on_heartbeat(packet(id, t0, 1_000), t0);
        }
        let (a, _) = live.newest_beat("d0");
        assert!(live.begin_hold("d0", a, 2));
        let (b, _) = live.newest_beat("d1");
        assert!(live.begin_hold("d1", b, 2));
        let (c, _) = live.newest_beat("d2");
        assert!(!live.begin_hold("d2", c, 2), "the Hub holds two at most");

        // d0 sends again: the one it had held is answered, and only the new one may be held.
        let (a2, released) = live.newest_beat("d0");
        assert!(released && !live.holding("d0", a));
        assert!(!live.begin_hold("d0", a, 2), "an older heartbeat can't be held after a newer one came in");
        assert!(live.begin_hold("d0", a2, 2));
        live.end_hold("d0", a2);
        assert!(!live.holding("d0", a2));
        assert!(!live.newest_beat("d0").1, "nothing held, nothing released");

        // Removing a device answers its held heartbeat.
        live.on_delete("d1");
        assert!(!live.holding("d1", b));

        // A device already reporting live: a held heartbeat released late to go live doesn't take that back.
        let _ = live.status(true, false, None, Some("d2"), false, false, t0 + 1.0);
        assert_eq!(live.on_heartbeat(packet("d2", t0 + 2.0, 1_100), t0 + 2.0).mode, "live");
        live.on_heartbeat(packet("d2", t0 + 4.0, 1_200), t0 + 4.0);
        assert!(live.devices["d2"].live_confirmed);
        assert_eq!(live.live_now("d2", t0 + 4.5).expect("still watched").mode, "live");
        assert!(live.devices["d2"].live_commanded && live.devices["d2"].live_confirmed);
    }

    #[test]
    fn a_held_heartbeat_released_to_go_live_keeps_the_device_online_until_its_first_live_heartbeat() {
        // (heartbeat, live interval, when the page opens during the hold, when the first live heartbeat comes in):
        // a 20 s heartbeat held 12 s, a 1 s live interval, and the default 10 s / 2 s with a slow first live read.
        for (heartbeat, live_interval, opened, first_live) in
            [(20, 2, 12.0, 15.5), (10, 1, 8.5, 11.5), (10, 2, 8.5, 12.0)]
        {
            let mut live = LiveState::new(heartbeat, live_interval, Vec::new());
            let t0 = 1_765_000_000.0;
            assert_eq!(live.on_heartbeat(packet("dev-1", t0, 1_000), t0).mode, "normal");
            let _ = live.status(true, false, None, Some("dev-1"), false, false, t0 + opened);
            assert_eq!(live.live_now("dev-1", t0 + opened).expect("goes live").mode, "live");

            // The page keeps reading while the device's first live read takes a few seconds.
            let st = live.status(true, false, None, Some("dev-1"), false, false, t0 + first_live - 0.5);
            let dev = st.get("devices").and_then(Json::as_array).and_then(|d| d.first()).cloned().unwrap();
            assert_eq!(dev.get("online").and_then(Json::as_bool), Some(true), "{heartbeat}/{live_interval}");
            assert_eq!(dev.get("live").and_then(Json::as_str), Some("starting"));

            let reply = live.on_heartbeat(packet("dev-1", t0 + first_live, 1_200), t0 + first_live);
            assert_eq!(reply.mode, "live");
            assert_eq!(reply.next, live_interval);
            let dev = &live.devices["dev-1"];
            assert_eq!(dev.online_gen, 1, "the same online session, not a reconnect");
            assert!(dev.live_commanded && dev.live_confirmed);
            assert_eq!(live.events.iter().filter(|e| e.kind == "online").count(), 1);
            assert!(!live.events.iter().any(|e| e.kind == "offline"));
        }
    }

    #[test]
    fn reconnect_generation_survives_event_ring_eviction_and_flags_cached_first_beat_with_clock_skew() {
        let mut live = LiveState::new(10, 2, Vec::new());
        let t0 = 1_765_000_000.0;
        let _ = live.status(true, false, None, None, false, false, t0);

        // Session 1: Device A (clock aligned) and Device B (clock 30s behind Hub) both negotiate live and report.
        live.on_heartbeat(packet("dev-a", t0, 1_000), t0);
        live.on_heartbeat(packet("dev-a", t0 + 2.0, 1_100), t0 + 2.0);
        live.on_heartbeat(packet("dev-a", t0 + 4.0, 1_200), t0 + 4.0);

        live.on_heartbeat(packet("dev-b", t0 - 30.0, 500), t0);
        live.on_heartbeat(packet("dev-b", t0 - 28.0, 500), t0 + 2.0);
        live.on_heartbeat(packet("dev-b", t0 - 26.0, 500), t0 + 4.0);

        // Device A times out (live timeout = 2*3 + 5 = 11s) -> sweep marks A offline at t0 + 20.
        let _ = live.status(true, false, None, None, false, false, t0 + 20.0);

        // Device A reconnects at t0 + 30 with a 12s-old cached first beat (sampleAt = t0 + 18, output = 1250),
        // followed by two rate-only heartbeats (no today) to complete live negotiation.
        live.on_heartbeat(packet("dev-a", t0 + 18.0, 1_250), t0 + 30.0);
        let rate_only = |id: &str, state: &str| HeartbeatPacket {
            today: None,
            today_outputs: BTreeMap::new(),
            today_sample_at: None,
            state: Some(state.to_string()),
            running_sessions: if state == "working" { 1 } else { 0 },
            active_tools: if state == "working" { vec!["claude".into()] } else { vec![] },
            ..packet(id, t0, 0)
        };
        live.on_heartbeat(rate_only("dev-a", "working"), t0 + 32.0);
        live.on_heartbeat(rate_only("dev-a", "working"), t0 + 34.0);

        // Flood > 35 working/idle transitions on Device B so A's offline/online events roll completely out of MAX_EVENTS (30)!
        for i in 0..36 {
            let st = if i % 2 == 0 { "idle" } else { "working" };
            live.on_heartbeat(rate_only("dev-b", st), t0 + 35.0 + (i as f64) * 0.1);
        }

        // Now Device A sends ONE real post-reconnect reading at t0 + 40 (sampleAt = t0 + 40, output = 1500).
        live.on_heartbeat(packet("dev-a", t0 + 40.0, 1_500), t0 + 40.0);

        let st = live.status(true, false, None, None, false, false, t0 + 41.0);
        let events = st.get("events").and_then(Json::as_array).expect("events");
        assert!(
            !events.iter().any(|e| e.get("device").and_then(Json::as_str) == Some("dev-a")),
            "dev-a events should have rolled out of MAX_EVENTS=30"
        );
        let devices = st.get("devices").and_then(Json::as_array).expect("devices");
        let dev_a = devices.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("dev-a")).unwrap();
        assert_eq!(dev_a.get("onlineGen").and_then(Json::integer), Some(2));
        assert_eq!(dev_a.get("onlineSince").and_then(Json::number), Some(t0 + 30.0));
        assert_eq!(dev_a.get("offlineAt").and_then(Json::number), Some(t0 + 20.0));

        let dev_b = devices.iter().find(|d| d.get("id").and_then(Json::as_str) == Some("dev-b")).unwrap();
        let skew_b = dev_b.get("clockSkew").and_then(Json::number).expect("dev-b clockSkew learned");
        assert!((skew_b + 30.0).abs() < 1.0, "expected ~-30s clock skew, got {skew_b}");

        let pts = st.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).expect("points");
        let a_pts: Vec<&Json> =
            pts.iter().filter(|p| p.get("device").and_then(Json::as_str) == Some("dev-a")).collect();
        // Pre-offline points (gen 1) and cached first beat (gen 2, sampleAt = t0+18 < onlineSince t0+30) MUST all be preSession=true!
        let pre_count = a_pts
            .iter()
            .filter(|p| p.get("output").is_some() && p.get("preSession").and_then(Json::as_bool) == Some(true))
            .count();
        let current_count = a_pts
            .iter()
            .filter(|p| p.get("output").is_some() && p.get("preSession").and_then(Json::as_bool) != Some(true))
            .count();
        assert_eq!(pre_count, 4, "3 pre-offline + 1 cached first beat must all be marked preSession");
        assert_eq!(current_count, 1, "only the 1 real post-reconnect reading counts in current session");

        // Now verify Device B (clock 30s behind Hub) reconnecting with a 12s-old cached first beat (sampleAt = now-30-12):
        let _ = live.status(true, false, None, None, false, false, t0 + 60.0);
        // Device B reconnects at t0 + 70 with cached sampleAt = (t0 + 70) - 30 - 12 = t0 + 28 -> preSession=true!
        live.on_heartbeat(packet("dev-b", t0 + 28.0, 600), t0 + 70.0);
        // Device B sends real post-reconnect beat at t0 + 76 (sampleAt = (t0 + 76) - 30 = t0 + 46) -> preSession=false!
        live.on_heartbeat(packet("dev-b", t0 + 46.0, 900), t0 + 76.0);
        let st2 = live.status(true, false, None, Some("dev-b"), false, false, t0 + 77.0);
        let b_pts = st2.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).expect("b points");
        let cached_b = b_pts.iter().find(|p| p.get("output").and_then(Json::integer) == Some(600)).unwrap();
        let real_b = b_pts.iter().find(|p| p.get("output").and_then(Json::integer) == Some(900)).unwrap();
        assert_eq!(cached_b.get("preSession").and_then(Json::as_bool), Some(true));
        assert_eq!(real_b.get("preSession").and_then(Json::as_bool), None);
    }

    #[test]
    fn live_pipeline_handles_usage_first_reconnect_hub_restart_epoch_clock_calibration_slow_first_connect_and_extreme_skew()
     {
        let t0 = 1_765_010_000.0;

        // 1) Usage-first reconnect without any status polling during >11s offline still advances onlineGen to 2!
        let mut live = LiveState::new(10, 2, Vec::new());
        let _ = live.status(true, false, None, None, false, false, t0);
        live.on_heartbeat(packet("dev-a", t0, 1_000), t0);
        live.on_heartbeat(packet("dev-a", t0 + 2.0, 1_100), t0 + 2.0);
        live.on_heartbeat(packet("dev-a", t0 + 4.0, 1_200), t0 + 4.0);
        // No status() call for 20s (> 11s live timeout). Device reconnects with POST /usage FIRST, then rate-only heartbeat.
        live.on_usage("dev-a", "dev-a", "macos", "aarch64", "6.0.47", None, None, t0 + 24.0);
        let rate_only = HeartbeatPacket {
            today: None,
            today_outputs: BTreeMap::new(),
            today_sample_at: None,
            ..packet("dev-a", t0, 0)
        };
        live.on_heartbeat(rate_only, t0 + 25.0);
        let st1 = live.status(true, false, None, None, false, false, t0 + 26.0);
        let dev_a = st1
            .get("devices")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .find(|d| d.get("id").and_then(Json::as_str) == Some("dev-a"))
            .unwrap();
        assert_eq!(
            dev_a.get("onlineGen").and_then(Json::integer),
            Some(2),
            "usage-first reconnect must advance onlineGen"
        );
        let pts1 = st1.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).unwrap();
        assert!(
            pts1.iter()
                .filter(|p| p.get("output").is_some())
                .all(|p| p.get("preSession").and_then(Json::as_bool) == Some(true)),
            "all pre-offline samples must be marked preSession after usage-first reconnect"
        );

        // 2) Distinct Hub boot epochs across restarts.
        let live2 = LiveState::new(10, 2, Vec::new());
        assert_ne!(live.epoch(), live2.epoch());
        assert_eq!(st1.get("samples").and_then(|s| s.get("epoch")).and_then(Json::as_str), Some(live.epoch()));

        // 5) Backward clock calibration (+30s fast -> 0s) with `sentAt`: all 5 post-calibration beats accepted,
        //    while a true delayed out-of-order regressed packet is still rejected.
        let mut live_cal = LiveState::new(10, 2, Vec::new());
        let _ = live_cal.status(true, false, None, None, false, false, t0);
        let with_sent = |id: &str, sample_at: f64, sent_at: f64, out: i64| HeartbeatPacket {
            sent_at: Some(sent_at),
            ..packet(id, sample_at, out)
        };
        for i in 0..3 {
            let now_i = t0 + (i as f64) * 2.0;
            live_cal.on_heartbeat(with_sent("dev-cal", now_i + 30.0, now_i + 30.0, 1_000 + i * 100), now_i);
        }
        // Calibrate backward from +30s to 0s and report 1300..1700.
        for i in 0..5 {
            let now_i = t0 + 6.0 + (i as f64) * 2.0;
            live_cal.on_heartbeat(with_sent("dev-cal", now_i, now_i, 1_300 + i * 100), now_i);
        }
        // Send a true delayed regressed packet from 10s ago (out=1100) -> must be rejected!
        live_cal.on_heartbeat(with_sent("dev-cal", t0 + 4.0, t0 + 4.0, 1_100), t0 + 16.0);
        let st_cal = live_cal.status(true, false, None, Some("dev-cal"), false, false, t0 + 17.0);
        let cal_outputs: Vec<i64> = st_cal
            .get("samples")
            .and_then(|s| s.get("points"))
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .filter_map(|p| p.get("output").and_then(Json::integer))
            .collect();
        assert_eq!(cal_outputs, vec![1000, 1100, 1200, 1300, 1400, 1500, 1600, 1700]);

        // 6) Slow-clock legacy client (-30s, NO sentAt) on first connection: right on Beat 3 once skew is learned,
        //    Beats 1, 2, 3 are ALL retroactively non-preSession (no waiting for Beat 4!).
        let mut live_slow = LiveState::new(10, 2, Vec::new());
        let _ = live_slow.status(true, false, None, None, false, false, t0);
        live_slow.on_heartbeat(packet("dev-slow", t0 - 30.0, 1_000), t0);
        live_slow.on_heartbeat(packet("dev-slow", t0 - 28.0, 1_100), t0 + 2.0);
        live_slow.on_heartbeat(packet("dev-slow", t0 - 26.0, 1_200), t0 + 4.0);
        let st_slow = live_slow.status(true, false, None, Some("dev-slow"), false, false, t0 + 5.0);
        let slow_pts = st_slow.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).unwrap();
        assert_eq!(slow_pts.len(), 3);
        assert!(
            slow_pts.iter().all(|p| p.get("preSession").and_then(Json::as_bool) != Some(true)),
            "all 3 beats from slow-clock legacy client must be non-preSession once skew is learned on Beat 3"
        );

        // 7) Extreme +/-630s clock skew with `sentAt` (and recovery to 0s) + legacy fallback >600s:
        let mut live_ext = LiveState::new(10, 2, Vec::new());
        let _ = live_ext.status(true, false, None, None, false, false, t0);
        for (id, offset) in [("fast-630", 630.0_f64), ("slow-630", -630.0_f64)] {
            for i in 0..5 {
                let now_i = t0 + (i as f64) * 2.0;
                live_ext.on_heartbeat(with_sent(id, now_i + offset, now_i + offset, 1_000 + i * 100), now_i);
            }
            // Clock recovers to 0s:
            live_ext.on_heartbeat(with_sent(id, t0 + 10.0, t0 + 10.0, 1_500), t0 + 10.0);
            let st_ext = live_ext.status(true, false, None, Some(id), false, false, t0 + 11.0);
            let pts = st_ext.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).unwrap();
            assert_eq!(pts.len(), 6, "{id} should preserve all 6 readings");
            assert!(
                pts.iter().all(|p| p.get("preSession").and_then(Json::as_bool) != Some(true)),
                "{id} fresh readings must never be marked preSession"
            );
        }
        // Legacy client without sentAt at +630s degrades to Hub receipt time cleanly:
        for i in 0..3 {
            let now_i = t0 + (i as f64) * 2.0;
            live_ext.on_heartbeat(packet("legacy-630", now_i + 630.0, 1_000 + i * 100), now_i);
        }
        let st_leg = live_ext.status(true, false, None, Some("legacy-630"), false, false, t0 + 5.0);
        let leg_pts = st_leg.get("samples").and_then(|s| s.get("points")).and_then(Json::as_array).unwrap();
        assert_eq!(leg_pts.len(), 3);
        assert!(leg_pts.iter().all(|p| p.get("preSession").and_then(Json::as_bool) != Some(true)));
    }
}
