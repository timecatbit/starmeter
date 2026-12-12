//! The statistics range on screen, read from every selected Harness: time bounds, the cache each range keeps, the
//! gateways that may share requests, and the bundle that merges every source.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;
use jiff::tz::TimeZone;

use crate::claude_usage::{self, Event as ClaudeEvent};
use crate::files::paths;
use crate::json::{Json, Object};
use crate::preferences::USAGE;
use crate::pricing::claude;
use crate::runtime::{self, HOURLY_RANGES, Loaded, PRICING_TABLES, RANGES, Runtime, now};
use crate::tally::{self, Carrier, GatewayLog, add, archive, local_day, offset_at};
use crate::time::{IsoTime, days_from_civil};
use crate::{claude_app, harness, object, pricing, py, shell};

/// A wall-clock time in a zone, as an aware Python datetime is: arithmetic on the wall clock, the offset looked up
/// when it becomes a moment.
#[derive(Clone)]
pub struct Wall {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub seconds: i64,
    pub microsecond: i64,
    pub zone: TimeZone,
}

impl Wall {
    pub fn at(moment: f64, zone: &TimeZone) -> Wall {
        let local = moment + offset_at(zone, moment) as f64;
        let mut whole = local.floor() as i64;
        let mut microsecond = ((local - local.floor()) * 1_000_000.0).round() as i64;
        // Rounded up to the next second, carried before the day is read: the last microsecond of a day rounds to the
        // next day's 00:00, not to 24:00 of its own (as Python's datetime has it).
        if microsecond >= 1_000_000 {
            microsecond -= 1_000_000;
            whole += 1;
        }
        let days = whole.div_euclid(86400);
        let (year, month, day) = py::civil_from_days(days);
        let seconds = whole - days * 86400;
        Wall { year, month, day, seconds, microsecond, zone: zone.clone() }
    }

    pub fn date(year: i64, month: i64, day: i64, zone: &TimeZone) -> Wall {
        Wall { year, month, day, seconds: 0, microsecond: 0, zone: zone.clone() }
    }

    pub fn timestamp(&self) -> f64 {
        let time = IsoTime {
            year: self.year,
            month: self.month,
            day: self.day,
            hour: self.seconds / 3600,
            minute: self.seconds / 60 % 60,
            second: self.seconds % 60,
            microsecond: self.microsecond,
            offset: None,
        };
        time.timestamp(&self.zone)
    }

    pub fn adding_days(&self, count: i64) -> Wall {
        let mut copy = self.clone();
        (copy.year, copy.month, copy.day) =
            py::civil_from_days(days_from_civil(self.year, self.month, self.day) + count);
        copy
    }

    /// Monday is 0, as datetime.weekday().
    pub fn weekday(&self) -> i64 {
        ((days_from_civil(self.year, self.month, self.day) % 7) + 7 + 3) % 7
    }
}

/// The cache of a tool's month read for 本月回本 alone (payback_month), by the tool's key.
pub const PAYBACK_MONTH: &str = "payback-month-";
/// Usage sources that require remote HTTP requests rather than local log files.
const REMOTE_USAGE: [&str; 2] = ["opencodex", "cursor"];

impl Runtime {
    /// OCX_TIMEZONE or TZ when set and known, else the system's zone.
    pub fn local_zone(&self) -> TimeZone {
        for key in ["OCX_TIMEZONE", "TZ"] {
            if let Some(name) = self.env(key) {
                if let Ok(zone) = TimeZone::get(name) {
                    return zone;
                }
                break;
            }
        }
        TimeZone::system()
    }

    pub fn selected_range(&self) -> String {
        let record = if self.is_desktop() {
            claude_app::read_object(&format!("{}/view-range.json", self.state_dir))
        } else {
            self.read_cache("view-range")
        };
        let value = record.get("range").and_then(Json::as_str).unwrap_or("today");
        if RANGES.iter().any(|(key, _)| *key == value) { value.to_string() } else { "today".into() }
    }

    pub fn range_bounds(&self, key: &str, now: f64, zone: &TimeZone) -> (f64, f64) {
        range_bounds(key, now, zone)
    }

    /// A range's cache: the price tables' stamps, the archive setting and the folders read are part of its name, so
    /// a change in any of them reads afresh.
    pub fn range_cache_name(&self, key: Option<&str>) -> String {
        let settings = self.settings();
        let mut pricing_parts = Vec::new();
        for name in PRICING_TABLES {
            let table = pricing::table(name);
            let source = table.get("source").and_then(Json::as_object);
            pricing_parts.push(source.and_then(|s| s.get("commit")).cloned().unwrap_or(Json::Null));
            pricing_parts.push(source.and_then(|s| s.get("committedAt")).cloned().unwrap_or(Json::Null));
        }
        let mut scope = vec![
            Json::from(vec!["collector", "ccusage-v2"]),
            Json::Array(vec!["pricing".into(), Json::Array(pricing_parts)]),
            Json::Array(vec!["keep".into(), settings.get("keepCleanedUsage").cloned().unwrap_or(Json::Bool(true))]),
        ];
        let visible = settings.get("visible").and_then(Json::as_array).cloned().unwrap_or_default();
        for key in USAGE {
            if visible.contains(&Json::from(key)) {
                scope.push(Json::from(vec![key.to_string(), self.source_path(key)]));
            }
        }
        if visible.contains(&Json::from("claude")) {
            let roots = claude_app::project_roots(&self.home, &self.environment);
            scope.push(Json::Array(vec!["claude-projects".into(), Json::from(roots)]));
        }
        // The counting time zone sets where each day begins: a change reads afresh, the system's too when no zone is
        // set (the computer moved to another zone, a TZ that only the system reads).
        scope.push(Json::Array(vec!["zone".into(), Json::from(zone_key(&self.local_zone(), now()))]));
        let key = key.map(String::from).unwrap_or_else(|| self.selected_range());
        let digest = py::sha256_hex(py::dumps(&Json::Array(scope)).as_bytes());
        format!("range_usage_{key}_{}", &digest[..12])
    }

    /// Where a source's records live on after its tool cleans them up, while 保留已清理记录的用量 is on.
    pub fn usage_archive(&self, source: &str, root: &str) -> Option<String> {
        if root.is_empty() || !self.settings().get("keepCleanedUsage").is_none_or(Json::is_truthy) {
            return None;
        }
        let expanded = paths::expand_user(root);
        let real = paths::resolve(&expanded)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| runtime::absolute(&expanded.to_string_lossy()));
        let digest = py::sha256_hex(real.as_bytes());
        Some(archive::location(Path::new(&self.state_dir), source, &digest[..12]).to_string_lossy().into_owned())
    }

    /// The host part of the OpenCodex address, without IPv6 brackets.
    pub fn base_host(&self) -> String {
        reqwest::Url::parse(&self.base)
            .ok()
            .and_then(|url| url.host_str().map(|host| host.trim_start_matches('[').trim_end_matches(']').to_string()))
            .unwrap_or_default()
    }

    pub fn base_is_local(&self) -> bool {
        ["127.0.0.1", "localhost", "::1"].contains(&self.base_host().as_str())
    }

    /// OpenCodex's own log of the requests it carried, when it runs on this machine; a remote one's isn't here.
    fn opencodex_request_log(&self) -> Option<String> {
        let path = format!("{}/usage.jsonl", self.ocx_home);
        (self.base_is_local() && Path::new(&path).exists()).then_some(path)
    }

    /// What each selected gateway logged, read once per refresh: None when its log can't be read here.
    fn gateway_logs(&self, enabled: &[&str], start: f64, end: f64) -> HashMap<String, Option<GatewayLog>> {
        let mut logs = HashMap::new();
        let cache = Path::new(&self.cache_dir);
        if enabled.contains(&"opencodex") {
            let log = self
                .opencodex_request_log()
                .and_then(|log| tally::gateway_requests(Path::new(&log), cache, start, end, "opencodex").ok());
            logs.insert("OpenCodex".to_string(), log);
        }
        let magpie = format!("{}/usage.jsonl", self.source_path("magpie"));
        if enabled.contains(&"magpie")
            && Path::new(&magpie).exists()
            && let Ok(log) = tally::gateway_requests(Path::new(&magpie), cache, start, end, "magpie")
        {
            logs.insert("Magpie".to_string(), Some(log));
        }
        logs
    }

    /// Gateways that may have carried this source's requests as well. Every selected source is checked against
    /// every other selected gateway; Summary counts such a request once, from the gateway.
    fn gateway_carriers(&self, source: &str, logs: &HashMap<String, Option<GatewayLog>>) -> Vec<Carrier> {
        let mut carriers = Vec::new();
        if let Some(entry) = logs.get("OpenCodex")
            && source != "opencodex"
        {
            // OpenCodex names its client only now and then, so any selected source's requests may be in its log.
            // Without the log, the local ChatGPT card defers to the proxy; others keep telling sessions by provider name.
            match entry {
                Some(log) => carriers.push(("OpenCodex".to_string(), Some(tally::requests_from(log, None)))),
                None if source == "codex" => carriers.push(("OpenCodex".to_string(), None)),
                None => {}
            }
        }
        if let Some(Some(log)) = logs.get("Magpie")
            && let Some(agents) = runtime::magpie_agents(source)
        {
            let agents: HashSet<String> = agents.iter().map(|agent| agent.to_string()).collect();
            carriers.push(("Magpie".to_string(), Some(tally::requests_from(log, Some(&agents)))));
        }
        carriers
    }

    // Claude

    pub fn claude_usage_live(&self, range_key: &str, now: f64, zone: &TimeZone, carriers: &mut [Carrier]) -> Object {
        let root = self.source_path("claude");
        // The desktop App, VS Code, JetBrains and terminal sessions share these transcripts; all of them count.
        let (files, _) = claude_app::transcript_files(&root, &self.home, &self.environment);
        let archive = self.usage_archive("claude", &root);
        if files.is_empty() && !archive.as_ref().is_some_and(|path| Path::new(path).exists()) {
            return object! { "error" => "未找到 Claude 用量记录" };
        }
        self.claude_usage_records(&root, range_key, now, zone, &files, carriers, archive.as_deref())
            .unwrap_or_else(|_| object! { "error" => "未找到 Claude 用量记录" })
    }

    #[allow(clippy::too_many_arguments)]
    fn claude_usage_records(
        &self,
        root: &str,
        range_key: &str,
        now: f64,
        zone: &TimeZone,
        files: &[String],
        carriers: &mut [Carrier],
        archive: Option<&str>,
    ) -> crate::Fallible<Object> {
        let (start, end) = range_bounds(range_key, now, zone);
        let real = paths::resolve(Path::new(root))
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| runtime::absolute(root));
        let database =
            format!("{}/claude-app-usage-v6-{}.sqlite3", self.cache_dir, &py::sha256_hex(real.as_bytes())[..12]);
        let (all, failures) =
            claude_usage::read_events(files, Path::new(&database), None, start, end, archive.map(Path::new))?;
        let events: Vec<ClaudeEvent> = all.into_iter().filter(|event| start <= event.ts && event.ts <= end).collect();
        let tally = |rows: &[ClaudeEvent]| claude_tally(rows, range_key, zone);
        let mut result = tally(&events);
        result.insert("source", "Claude App 与 Claude Code");
        result.insert("pricingDate", claude::PRICING_DATE);
        result.insert("day", local_day(now, zone));
        if !carriers.is_empty() {
            // Requests a gateway such as Magpie also logged count once in Summary, from the gateway.
            let mut counted: Vec<ClaudeEvent> = Vec::new();
            let mut carried: Vec<(String, Vec<ClaudeEvent>)> = Vec::new();
            for event in &events {
                let m = event.metrics;
                let view = object! {
                    "input" => m[0], "output" => m[1], "writes" => m[2] + m[3], "cached" => m[4], "timestamp" => event.ts,
                };
                let owner = carriers.iter_mut().find_map(|(name, requests)| {
                    requests
                        .as_mut()
                        .filter(|requests| !requests.is_empty())
                        .and_then(|requests| tally::carried_by(requests, &view).then(|| name.clone()))
                });
                match owner {
                    Some(owner) => match carried.iter_mut().find(|(name, _)| *name == owner) {
                        Some((_, rows)) => rows.push(event.clone()),
                        None => carried.push((owner, vec![event.clone()])),
                    },
                    None => counted.push(event.clone()),
                }
            }
            for (key, value) in summary_parts(&counted, &carried, tally) {
                result.insert(key, value);
            }
        }
        if failures > 0 {
            result.insert("partial", true);
            result.insert("warning", "部分记录无法读取");
        }
        Ok(result)
    }

    // The range bundle

    /// Reads one source for the range; a failure reads as an error, never as zero.
    fn collect(
        &self,
        source: &str,
        key: &str,
        now: f64,
        zone: &TimeZone,
        logs: &HashMap<String, Option<GatewayLog>>,
        enabled: &[&str],
    ) -> Object {
        let (start, end) = range_bounds(key, now, zone);
        let mut carriers = self.gateway_carriers(source, logs);
        match source {
            "opencodex" => {
                return if self.opencodex_configured() {
                    self.opencodex_range_usage_live(key, now)
                } else {
                    object! { "error" => "未配置 OpenCodex" }
                };
            }
            // Cursor's calls never pass a gateway; only the ones it reported to Magpie are in a gateway's log.
            "cursor" => {
                let mut magpie: Vec<Carrier> = carriers.into_iter().filter(|(name, _)| name == "Magpie").collect();
                return self.cursor_range_usage_live(start, end, now, &mut magpie);
            }
            "claude" => return self.claude_usage_live(key, now, zone, &mut carriers),
            _ => {}
        }
        let root = self.source_path(source);
        if root.is_empty() {
            return object! { "error" => "请选择记录目录" };
        }
        let kept = self.usage_archive(source, &root);
        let kept = kept.as_deref().map(Path::new);
        let exclude = enabled.contains(&"opencodex");
        let cache = Path::new(&self.cache_dir);
        let carried = Some(carriers.as_mut_slice());
        let read = match source {
            "magpie" => harness::jsonl_usage(
                source,
                &root,
                cache,
                start,
                end,
                zone,
                false,
                carried,
                Some(&harness::magpie_price),
                kept,
            ),
            "gemini" => harness::gemini_usage(&root, cache, start, end, zone, exclude, carried, kept),
            "opencode" => harness::opencode_usage(&root, start, end, zone, exclude, carried),
            _ => harness::jsonl_usage(source, &root, cache, start, end, zone, exclude, carried, None, kept),
        };
        read.unwrap_or_else(|_| object! { "error" => "记录暂不可用" })
    }

    /// This month of a tool that isn't on the homepage, for a subscription's 本月回本: read on its own every ten
    /// minutes, never a card or part of Summary. A tool on the homepage is weighed from the month's own figures.
    pub fn payback_month(&self, source: &str) -> Loaded {
        let name = format!("{PAYBACK_MONTH}{source}");
        self.cached_fetch(&name, 600.0, 60.0, || {
            let zone = self.local_zone();
            let now = now();
            let (start, end) = range_bounds("month", now, &zone);
            let result = self.collect(source, "month", now, &zone, &HashMap::new(), &[source]);
            Ok((Some(object! { "range" => "month", "start" => start, "end" => end, source => result }), None))
        })
    }

    /// Whether any enabled remote usage source (`opencodex`, `cursor`) is missing or older than `ttl` in this range's
    /// cache. Kept separate from `fetchedAt` so pinned `refresh_live` (which updates local logs every 2 seconds) never
    /// starves regular `--refresh-range` remote refreshes (`LIVE-RANGE-1`).
    pub fn remote_usage_due(&self, key: &str, ttl: f64) -> bool {
        if ttl.is_infinite() {
            return false;
        }
        let enabled_remote: Vec<&str> = REMOTE_USAGE.into_iter().filter(|source| self.module_enabled(source)).collect();
        if enabled_remote.is_empty() {
            return false;
        }
        let record = self.read_cache(&self.range_cache_name(Some(key)));
        let Some(payload) = record.get("payload").and_then(Json::as_object) else {
            return true;
        };
        if enabled_remote.iter().any(|source| !payload.contains_key(source)) {
            return true;
        }
        let remote_at = payload
            .get("remoteAt")
            .and_then(Json::python_float)
            .or_else(|| record.get("fetchedAt").and_then(Json::python_float))
            .unwrap_or(0.0);
        let age = now() - remote_at;
        age < 0.0 || age >= ttl
    }

    /// Every selected Harness for one range, cached a minute (longer while the panel is closed). Each source keeps
    /// the time of its own last good read, and a failed read keeps its last good figures, marked as such.
    pub fn range_usage(&self, key: Option<&str>, ttl: Option<f64>) -> Loaded {
        self.range_usage_with(key, ttl, false)
    }

    /// Live-tick range refresh: re-indexes local logs immediately while keeping cached figures for network sources
    /// (`opencodex`, `cursor`) so a 2-second live tick never blocks 12-24 seconds on HTTP requests.
    pub fn range_usage_local(&self, key: Option<&str>, ttl: Option<f64>) -> Loaded {
        self.range_usage_with(key, ttl, true)
    }

    fn range_usage_with(&self, key: Option<&str>, ttl: Option<f64>, local_only: bool) -> Loaded {
        let key = key.map(String::from).unwrap_or_else(|| self.selected_range());
        let name = self.range_cache_name(Some(&key));
        let base_ttl = ttl.unwrap_or_else(|| self.refresh_ttl(60.0));
        // A pinned `refresh_live` refreshes `fetchedAt` every 2s while reusing cached remote sources. When a regular
        // refresh runs and any remote source is missing or past `base_ttl`, force a full fetch (`LIVE-RANGE-1`).
        let effective_ttl = if !local_only && self.remote_usage_due(&key, base_ttl) { 0.0 } else { base_ttl };
        self.cached_fetch(&name, effective_ttl, 60.0, || {
            let zone = self.local_zone();
            let now = now();
            let (start, end) = range_bounds(&key, now, &zone);
            let enabled: Vec<&str> = USAGE.into_iter().filter(|key| self.module_enabled(key)).collect();
            // Python gives 全部 a start of the integer 0.
            let mut bundle = object! {
                "range" => key.as_str(),
                "start" => if key == "all" { Json::Int(0) } else { Json::Double(start) },
                "end" => end,
            };
            let logs = self.gateway_logs(&enabled, start, end);
            let record = self.read_cache(&name);
            let previous = record.get("payload").and_then(Json::as_object).cloned().unwrap_or_default();
            let is_remote = |source: &str| REMOTE_USAGE.contains(&source);
            let results: Vec<Option<Object>> = std::thread::scope(|scope| {
                let handles: Vec<_> =
                    enabled
                        .iter()
                        .map(|source| {
                            let (logs, enabled, zone, key) = (&logs, &enabled, &zone, &key);
                            // Always skip remote HTTP sources on live ticks, even on a cold cache, so a slow remote
                            // never stalls live updates; regular `--refresh-range` fills them (`LIVE-RANGE-2`).
                            let skip = local_only && is_remote(source);
                            scope.spawn(move || {
                                if skip { None } else { Some(self.collect(source, key, now, zone, logs, enabled)) }
                            })
                        })
                        .collect();
                handles.into_iter().map(|handle| handle.join().ok().flatten()).collect()
            });
            for (source, result) in enabled.iter().zip(results) {
                let Some(result) = result else {
                    if let Some(last) = previous.get(source).and_then(Json::as_object).cloned() {
                        bundle.insert(*source, last);
                    }
                    continue;
                };
                let last = previous.get(source).and_then(Json::as_object).cloned().unwrap_or_default();
                let failed = result.get("error").is_some_and(Json::is_truthy);
                if failed && last.get("summary").is_some_and(Json::is_truthy) {
                    let mut kept = last.clone();
                    kept.insert("refreshError", result.get("error").cloned().unwrap_or(Json::Null));
                    kept.insert(
                        "readAt",
                        py::or(last.get("readAt"), record.get("fetchedAt").cloned().unwrap_or(Json::Null)),
                    );
                    bundle.insert(*source, kept);
                } else if failed {
                    bundle.insert(*source, result);
                } else {
                    let mut fresh = result;
                    fresh.insert("readAt", runtime::now());
                    bundle.insert(*source, fresh);
                }
            }
            if local_only {
                let had_remote = REMOTE_USAGE.iter().any(|s| previous.contains_key(s));
                let prev_remote_at = previous
                    .get("remoteAt")
                    .and_then(Json::python_float)
                    .or_else(|| if had_remote { record.get("fetchedAt").and_then(Json::python_float) } else { None })
                    .unwrap_or(0.0);
                bundle.insert("remoteAt", prev_remote_at);
            }
            Ok((Some(bundle), None))
        })
    }

    /// Closed panels use a relaxed cadence (3 min on AC, 5 min on battery); visible ones keep their normal TTL.
    pub fn refresh_ttl(&self, base: f64) -> f64 {
        let (visible, battery) = self.memoized("cadence", || self.refresh_cadence());
        if visible { base } else { base.max(if battery { 300.0 } else { 180.0 }) }
    }

    pub fn on_battery(&self) -> bool {
        if !cfg!(target_os = "macos") {
            return false;
        }
        let mut power = self.read_cache("power-state");
        let now = now();
        if now - power.get("checkedAt").and_then(Json::python_float).unwrap_or(0.0) > 300.0
            && let Some(output) = shell::run(&["/usr/bin/pmset", "-g", "batt"], 2.0, None, None)
        {
            power = object! { "schema" => 1, "battery" => output.contains("'Battery Power'"), "checkedAt" => now };
            self.write_json_cache(&self.cache_path("power-state"), &Json::Object(power.clone()));
        }
        power.get("battery").is_some_and(Json::is_truthy)
    }

    fn refresh_cadence(&self) -> (bool, bool) {
        if let Some(cadence) = &self.host_cadence {
            let (visible, battery) = cadence();
            return (visible, battery || (!visible && self.on_battery()));
        }
        if cfg!(windows) {
            // The tray says whether its panel is open.
            return (self.environment.get("OCX_PANEL_VISIBLE").map(String::as_str) == Some("1"), false);
        }
        let state = self.read_cache("panel-state");
        // A phone looking at the homepage (在手机上看) keeps the open panel's pace while it reads.
        let watched = state.get("visible") == Some(&Json::Bool(true))
            || state.get("phoneUntil").and_then(Json::python_float).is_some_and(|until| until > now());
        if watched
            && let Some(pid) = state.get("pid").filter(|pid| pid.as_bool().is_none()).and_then(Json::integer)
            && let Ok(pid) = u32::try_from(pid)
            && crate::platform::alive(pid)
        {
            return (true, false);
        }
        (false, self.on_battery())
    }
}

/// A counting zone as range caches know it: its IANA name, else (a zone the system gives without one) its offsets from
/// UTC on the first of January and of July this year, in seconds.
pub fn zone_key(zone: &TimeZone, now: f64) -> String {
    if let Some(name) = zone.iana_name() {
        return name.to_string();
    }
    let year = Wall::at(now, zone).year;
    let offset = |month: i64| {
        let midday = Wall::date(year, month, 1, zone).timestamp() + 43200.0;
        jiff::Timestamp::from_second(midday as i64).map_or(0, |at| zone.to_offset(at).seconds())
    };
    format!("{}/{}", offset(1), offset(7))
}

/// Exact timestamp of the next local midnight ending the calendar day that starts at `day_start` in `zone`
/// (handles 23h, 23.5h, 24h, 24.5h, and 25h DST transition days).
pub fn next_local_midnight(day_start: f64, zone: &TimeZone) -> f64 {
    let wall = Wall::at(day_start + 43_200.0, zone);
    Wall::date(wall.year, wall.month, wall.day, zone).adding_days(1).timestamp()
}

pub fn range_bounds(key: &str, now: f64, zone: &TimeZone) -> (f64, f64) {
    // The last 24 hours are 86,400 seconds back from this moment, whatever the clocks did: a wall-clock day back
    // is 23 or 25 hours on the day a zone changes its clocks. The calendar ranges below keep the zone's days.
    if key == "24h" {
        return (now - 86400.0, now);
    }
    let wall = Wall::at(now, zone);
    let day = Wall::date(wall.year, wall.month, wall.day, zone);
    // Yesterday ends at the last moment before midnight a timestamp can hold: every reader counts both ends, and
    // midnight belongs to today. A millisecond before left a record at 23:59:59.9997 in neither day.
    if key == "yesterday" {
        return (day.adding_days(-1).timestamp(), day.timestamp().next_down());
    }
    let start = match key {
        "today" => Some(day.clone()),
        "7d" => Some(day.adding_days(-6)),
        "30d" => Some(day.adding_days(-29)),
        "week" => Some(day.adding_days(-day.weekday())),
        "month" => Some(Wall::date(wall.year, wall.month, 1, zone)),
        _ => None,
    };
    // The end is this very moment; rebuilding it from the wall clock would pick the first of an hour seen twice.
    (start.map_or(0.0, |start| start.timestamp()), now)
}

fn claude_empty() -> Object {
    object! {
        "totalTokens" => 0, "inputTokens" => 0, "outputTokens" => 0, "cacheReadInputTokens" => 0, "cacheCreationInputTokens" => 0,
        "requests" => 0, "estimatedCostUsd" => 0, "unpricedRequests" => 0, "recordedCostRequests" => 0,
    }
}

/// Claude's card totals: tokens with cache reads and writes in the input, recorded costs first, hours only for the
/// ranges whose chart is hourly.
pub fn claude_tally(rows: &[ClaudeEvent], range_key: &str, zone: &TimeZone) -> Object {
    let mut summary = claude_empty();
    let mut days: IndexMap<String, Object> = IndexMap::new();
    let mut hours: IndexMap<i64, Object> = IndexMap::new();
    let mut models: IndexMap<String, Object> = IndexMap::new();
    let mut projects: IndexMap<String, Object> = IndexMap::new();
    let mut sessions: HashSet<Vec<u8>> = HashSet::new();
    let mut first: Option<f64> = None;
    let hourly = HOURLY_RANGES.contains(&range_key);
    for row in rows {
        let [i, o, w5, w1, r] = row.metrics;
        let metrics = row.metrics.map(|count| count as f64);
        let cost = row.cost.or_else(|| {
            claude::cost(
                &row.model,
                &metrics,
                row.speed.as_deref().unwrap_or("standard"),
                row.geo.as_deref().unwrap_or("global"),
                row.tier.as_deref().unwrap_or("standard"),
            )
        });
        first = Some(first.map_or(row.ts, |first| first.min(row.ts)));
        let day = local_day(row.ts, zone);
        sessions.insert(row.session.clone().unwrap_or_default());
        let count = |target: &mut Object| {
            let mut bump = |key: &str, amount: Json| {
                let current = target.get(key).cloned().unwrap_or(Json::Int(0));
                target.insert(key, add(&current, &amount));
            };
            bump("totalTokens", Json::Int(i + o + w5 + w1 + r));
            bump("inputTokens", Json::Int(i + w5 + w1 + r));
            bump("outputTokens", Json::Int(o));
            bump("cacheReadInputTokens", Json::Int(r));
            bump("cacheCreationInputTokens", Json::Int(w5 + w1));
            bump("requests", Json::Int(1));
            match cost {
                Some(cost) => bump("estimatedCostUsd", Json::Double(cost)),
                None => bump("unpricedRequests", Json::Int(1)),
            }
            if row.cost.is_some() {
                bump("recordedCostRequests", Json::Int(1));
            }
        };
        count(&mut summary);
        count(models.entry(row.model.clone()).or_insert_with(claude_empty));
        let project = row.project.clone().filter(|project| !project.is_empty()).unwrap_or_default();
        count(projects.entry(project).or_insert_with(claude_empty));
        count(days.entry(day).or_insert_with(claude_empty));
        if hourly {
            let hour = (row.ts / 3600.0).floor() as i64 * 3600;
            count(hours.entry(hour).or_insert_with(claude_empty));
        }
    }
    summary.insert("sessions", sessions.len() as i64);
    let requests = summary.get("requests").and_then(Json::number).unwrap_or(0.0);
    let unpriced = summary.get("unpricedRequests").and_then(Json::number).unwrap_or(0.0);
    summary.insert("coverageRatio", (requests - unpriced) / requests.max(1.0));
    let named = |rows: IndexMap<String, Object>, field: &str| -> Json {
        Json::Array(
            rows.into_iter()
                .map(|(key, mut row)| {
                    row.insert(field, key);
                    row.into()
                })
                .collect(),
        )
    };
    days.sort_keys();
    hours.sort_keys();
    object! {
        "summary" => summary,
        "models" => named(models, "model"),
        "projects" => named(projects, "project"),
        "days" => named(days, "date"),
        "hours" => Json::Array(hours.into_iter().map(|(hour, mut row)| { row.insert("timestamp", hour); row.into() }).collect()),
        "firstActivityAt" => first,
    }
}

/// Summary's share of a source, plus each gateway's share.
pub fn summary_parts<T>(counted: &[T], carried: &[(String, Vec<T>)], tally: impl Fn(&[T]) -> Object) -> Object {
    let part = |rows: &[T]| -> Json {
        let result = tally(rows);
        let kept: Object = ["summary", "models", "days", "hours", "firstActivityAt"]
            .into_iter()
            .map(|key| (key, result.get(key).cloned().unwrap_or(Json::Null)))
            .collect();
        kept.into()
    };
    let counts: Object = carried.iter().map(|(name, rows)| (name.clone(), Json::Int(rows.len() as i64))).collect();
    let parts: Object = carried.iter().map(|(name, rows)| (name.clone(), part(rows))).collect();
    object! { "counted" => part(counted), "carried" => counts, "carriedParts" => parts }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    #[test]
    fn range_caches_expire_at_midnight_in_the_counting_zone() {
        let home = std::env::temp_dir().join(format!("starmeter-zone-{}", runtime::random_hex(6)));
        let system_day = runtime::today();
        // These two dates always differ, regardless of the test machine's clock and zone.
        for zone_name in ["Pacific/Kiritimati", "Pacific/Honolulu"] {
            let env = HashMap::from([
                ("HOME".into(), home.to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".into(), home.to_string_lossy().into_owned()),
                ("OCX_TIMEZONE".into(), zone_name.to_string()),
            ]);
            let rt = Runtime::new(env, "starmeter");
            let date = local_day(now(), &rt.local_zone());
            if date == system_day {
                continue;
            }
            let key = rt.range_cache_name(Some("today"));
            let old = object! {
                "schema" => 1, "day" => system_day.clone(), "fetchedAt" => now(),
                "payload" => object! { "range" => "today" },
            };
            rt.write_json_cache(&rt.cache_path(&key), &Json::Object(old));
            assert!(rt.read_cache(&key).is_empty());
            rt.cached_fetch(&key, 60.0, 60.0, || Ok((Some(object! { "range" => "today" }), None)));
            assert_eq!(rt.read_cache(&key).get("day"), Some(&Json::from(date)));
        }
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn standalone_payback_uses_the_fetch_month_even_without_a_day_field() {
        let home = std::env::temp_dir().join(format!("starmeter-payback-{}", runtime::random_hex(6)));
        let rt = Runtime::new(
            HashMap::from([
                ("HOME".into(), home.to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".into(), home.to_string_lossy().into_owned()),
                ("OCX_TIMEZONE".into(), "Pacific/Kiritimati".into()),
            ]),
            "starmeter",
        );
        let key = format!("{PAYBACK_MONTH}claude");
        for (at, valid) in [(now(), true), (now() - 32.0 * 86_400.0, false)] {
            let record = object! { "schema" => 1, "fetchedAt" => at, "payload" => object! { "range" => "month" } };
            rt.write_json_cache(&rt.cache_path(&key), &Json::Object(record));
            assert_eq!(!rt.read_cache(&key).is_empty(), valid);
        }
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn the_last_microsecond_of_a_day_rounds_to_the_next_days_midnight() {
        // 2026-11-24 00:00 UTC less 0.4 µs: rounded to the microsecond it is the 24th's midnight, not 24:00 of the 23rd.
        let utc = zone("UTC");
        let wall = Wall::at(1_795_478_400.0 - 0.000_000_4, &utc);
        assert_eq!((wall.year, wall.month, wall.day, wall.seconds, wall.microsecond), (2026, 11, 24, 0, 0));
        let wall = Wall::at(1_795_478_400.0 - 0.25, &utc);
        assert_eq!((wall.day, wall.seconds, wall.microsecond), (23, 86_399, 750_000));
        // Before 1970 too: the day is read after the carry.
        let wall = Wall::at(-86_400.0 - 0.000_000_4, &utc);
        assert_eq!((wall.year, wall.month, wall.day, wall.seconds), (1969, 12, 31, 0));
    }

    /// The moments here were worked out from the zones' own rules, not from the Python reference, which used to
    /// take a wall-clock day back as well (RANGE-1).
    #[test]
    fn the_last_24_hours_are_86_400_seconds_across_a_clock_change() {
        let new_york = zone("America/New_York");
        // 2026-03-08 12:00 EDT, the day the clocks went forward: a wall-clock day back is 12:00 EST, 23 hours ago.
        let spring = 1_772_985_600.0;
        let (start, end) = range_bounds("24h", spring, &new_york);
        assert_eq!((start, end), (1_772_899_200.0, spring), "2026-03-07 11:00 EST");
        assert_eq!(end - start, 86_400.0);
        // 2026-11-01 12:00 EST, the day they went back: a wall-clock day back is 12:00 EDT, 25 hours ago.
        let autumn = 1_793_552_400.0;
        let (start, end) = range_bounds("24h", autumn, &new_york);
        assert_eq!((start, end), (1_793_466_000.0, autumn), "2026-10-31 13:00 EDT");
        assert_eq!(end - start, 86_400.0);
        // Lord Howe Island moves its clocks by half an hour: 2026-04-05 12:00 (+10:30), the day they went back.
        let (start, end) = range_bounds("24h", 1_775_352_600.0, &zone("Australia/Lord_Howe"));
        assert_eq!((start, end), (1_775_266_200.0, 1_775_352_600.0), "2026-04-04 12:30 (+11:00)");
        // A zone without a clock change reads as before: 2026-03-08 12:00 in Taipei.
        assert_eq!(range_bounds("24h", 1_772_942_400.0, &zone("Asia/Taipei")), (1_772_856_000.0, 1_772_942_400.0));
    }

    #[test]
    fn calendar_ranges_keep_the_zones_days_on_a_clock_change() {
        let new_york = zone("America/New_York");
        // 2026-03-08 12:00 EDT: today began at midnight EST, 11 real hours earlier.
        let spring = 1_772_985_600.0;
        assert_eq!(range_bounds("today", spring, &new_york), (1_772_946_000.0, spring));
        assert_eq!(range_bounds("yesterday", spring, &new_york), (1_772_859_600.0, 1_772_946_000f64.next_down()));
        assert_eq!(range_bounds("7d", spring, &new_york).0, 1_772_427_600.0, "2026-03-02 00:00 EST");
        assert_eq!(range_bounds("week", spring, &new_york).0, 1_772_427_600.0, "Monday 2026-03-02");
        assert_eq!(range_bounds("month", spring, &new_york).0, 1_772_341_200.0, "2026-03-01 00:00 EST");
        // 2026-11-01 12:00 EST: today began at midnight EDT, 13 real hours earlier.
        let autumn = 1_793_552_400.0;
        assert_eq!(range_bounds("today", autumn, &new_york), (1_793_505_600.0, autumn));
        assert_eq!(range_bounds("30d", autumn, &new_york).0, 1_791_000_000.0, "2026-10-03 00:00 EDT");
        assert_eq!(range_bounds("all", autumn, &new_york), (0.0, autumn));
    }

    #[test]
    fn pinned_refresh_live_skips_cold_remote_and_never_starves_regular_remote_refresh() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let base = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = hits.clone();
        let stop_bg = stop.clone();
        let worker = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match server.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let mut buf = [0u8; 4096];
                        let _ = stream.read(&mut buf);
                        let body = r#"{"summary":{"totalTokens":900,"totalRequests":2,"estimatedCostUsd":0.09},"models":[],"days":[],"start":0,"bucketSeconds":60,"series":[]}"#;
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(reply.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let home = std::env::temp_dir().join(format!("starmeter-live-range-{}", crate::runtime::random_hex(6)));
        std::fs::create_dir_all(&home).unwrap();
        let state = home.join("state");
        let cache = home.join("cache");
        let home_str = home.to_string_lossy().into_owned();
        let environment: HashMap<String, String> = [
            ("HOME", home_str.clone()),
            ("OCX_STATE_DIR", state.to_string_lossy().into_owned()),
            ("OCX_CACHE_DIR", cache.to_string_lossy().into_owned()),
            ("OCX_BASE_URL", base),
            ("OCX_ADMIN_TOKEN", "test-token".to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let mut prefs = crate::preferences::defaults();
        prefs.insert("visible", Json::Array(vec!["summary".into(), "opencodex".into(), "sessions".into()]));
        crate::preferences::write(&state, prefs).unwrap();
        let mut runtime = Runtime::new(environment, "starmeter");
        runtime.home = home_str;

        // LIVE-RANGE-2: cold cache `refresh_live` must never issue remote HTTP requests, yet must still refresh sessions
        // and leave `usage_ranges_due` dirty for regular `--refresh-range`.
        assert!(runtime.refresh_live());
        assert_eq!(hits.load(Ordering::SeqCst), 0, "cold refresh_live must skip remote OpenCodex");
        assert!(Path::new(&runtime.cache_path("sessions")).exists(), "sessions cache written even on cold range");
        assert!(runtime.usage_ranges_due().contains(&"today".to_string()), "cold remote must remain due");

        // LIVE-RANGE-1: seed an expired cache (15 min old, no `remoteAt` yet), run `refresh_live` (which bumps
        // `fetchedAt` to now), then confirm `usage_ranges_due()` and `refresh_usage_range()` still refresh OpenCodex.
        let old_at = runtime::now() - 900.0;
        let cache_name = runtime.range_cache_name(Some("today"));
        let seed = object! {
            "schema" => 1,
            "day" => runtime::today(),
            "fetchedAt" => old_at,
            "connection" => runtime.connection_fingerprint(&cache_name),
            "payload" => object! {
                "range" => "today",
                "opencodex" => object! {
                    "summary" => object! { "totalTokens" => 100, "requests" => 1 },
                    "readAt" => old_at,
                },
            },
        };
        runtime.write_json_cache(&runtime.cache_path(&cache_name), &Json::Object(seed));
        assert!(runtime.refresh_live());
        assert_eq!(hits.load(Ordering::SeqCst), 0, "pinned refresh_live still reuses cached OpenCodex");
        assert!(
            runtime.usage_ranges_due().contains(&"today".to_string()),
            "expired remote must stay due after refresh_live bumped fetchedAt"
        );
        assert!(runtime.refresh_usage_range(true));
        assert!(hits.load(Ordering::SeqCst) > 0, "regular refresh_usage_range must fetch remote OpenCodex");
        assert!(
            !runtime.usage_ranges_due().contains(&"today".to_string()),
            "remote becomes fresh after regular refresh_usage_range"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = worker.join();
        let _ = std::fs::remove_dir_all(home);
    }
}
