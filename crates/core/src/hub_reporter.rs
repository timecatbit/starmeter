//! Local measurements and negotiated pacing shared by the app and the headless reporter.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::{
    dashboard, hub_sync,
    json::{Json, Object},
    live_rate::RateWindow,
    object, preferences,
    runtime::{Runtime, now},
};

/// How old a SwiftBar run's saved reading may be and still give the next run a speed: SwiftBar refreshes in the
/// background every three to five minutes, on battery about six (R13-6).
const SWIFTBAR_BASELINE_SECS: f64 = 600.0;

/// A heartbeat sent or answered while the connection was being changed or removed: not the Hub's error, and nothing
/// of it is kept.
const CONFIGURATION_CHANGED: &str = "Hub configuration changed";

#[derive(Default)]
pub struct Reporter {
    window: RateWindow,
    last_read: Option<f64>,
    today: Option<Object>,
    live_mode: bool,
    failures: usize,
    fast_first_beat: bool,
    /// A reporter that keeps beating (the app, `agent run`) and so acts on a live answer; a single heartbeat
    /// (`agent run --once`, a SwiftBar run) is not one.
    keeps_beating: bool,
    last_lease_write: Option<f64>,
}

pub struct Instruction {
    pub next: u64,
    pub send_usage: bool,
}

impl Reporter {
    /// Creates a reporter for a long-running desktop app or CLI agent: its very first heartbeat uses the already-cached
    /// `today` and `sessions` files without blocking on a full log rescan so reconnecting appears online immediately.
    pub fn daemon() -> Self {
        Self { fast_first_beat: true, keeps_beating: true, ..Self::default() }
    }

    /// Not yet live: the Hub may keep this heartbeat's answer until someone opens 实时, so the device goes live at
    /// once rather than at its next heartbeat (用户：感觉10多秒钟才能连接上设备). An older Hub answers at once. A single
    /// heartbeat has no next one to go live with: held, `agent run --once` sat 9 s doing nothing (R15-14).
    fn asks_to_wait(&self, live: bool) -> bool {
        live && !self.live_mode && self.keeps_beating
    }

    pub fn retry_delay(&mut self) -> u64 {
        self.live_mode = false;
        let delay = [10, 20, 30, 60][self.failures.min(3)];
        self.failures = self.failures.saturating_add(1);
        delay
    }

    pub fn beat(
        &mut self,
        runtime: &Runtime,
        fallback: u64,
        no_live: bool,
        swiftbar: bool,
    ) -> Result<Instruction, String> {
        let state = Path::new(&runtime.state_dir);
        let cfg = hub_sync::load_config(state).ok_or("Hub is not configured")?;
        let live = cfg.live && !no_live && !swiftbar;
        let moment = now();
        let interval = if live && self.live_mode {
            0.0
        } else if runtime.mac_app && runtime.on_battery() {
            60.0
        } else {
            30.0
        };
        let zone = runtime.local_zone();
        let day = crate::tally::local_day(moment, &zone);
        // R13-6: SwiftBar constructs a fresh Reporter per run; restore its previous reading so gateway/tool output
        // produces real speed and marks the device working across plugin ticks.
        let mut seeded: Option<(f64, BTreeMap<String, i64>)> = None;
        if swiftbar && self.last_read.is_none() {
            let saved = runtime.read_cache("hub-swiftbar-rate");
            if let (Some(saved_day), Some(saved_at), Some(map)) = (
                saved.get("day").and_then(Json::as_str),
                saved.get("at").and_then(Json::number),
                saved.get("outputs").and_then(Json::as_object),
            ) && saved_day == day
                && saved_at.is_finite()
                && moment > saved_at
                && moment - saved_at <= SWIFTBAR_BASELINE_SECS
            {
                let prev_outputs: BTreeMap<String, i64> =
                    map.iter().filter_map(|(k, v)| Some((k.clone(), v.integer()?.max(0)))).collect();
                seeded = Some((saved_at, prev_outputs.clone()));
                self.window.seed_baseline(saved_day, saved_at, prev_outputs);
            }
        }
        let mut average: Option<(f64, BTreeMap<String, f64>)> = None;
        // The first beat answers from caches at once; the sessions are read from the next.
        let first_beat = self.fast_first_beat && !swiftbar;
        if self.fast_first_beat && !swiftbar {
            self.fast_first_beat = false;
            let cached = runtime.read_cache(&runtime.range_cache_name(Some("today")));
            if let Some(bundle) = cached
                .get("payload")
                .and_then(Json::as_object)
                .filter(|b| crate::devices::range_day(b, &zone).as_deref() == Some(&day))
            {
                let sample_at = cached
                    .get("fetchedAt")
                    .and_then(Json::number)
                    .filter(|t| t.is_finite() && *t > 0.0 && *t <= moment)
                    .unwrap_or(moment);
                let (mut today, outputs) = today_from_bundle(runtime, &day, sample_at, bundle, &zone);
                if moment - sample_at > 1.0 {
                    today.insert("cached", true);
                }
                self.today = Some(today);
                self.window.seed_baseline(&day, sample_at, outputs);
                if moment - sample_at >= 0.0 && moment - sample_at < interval {
                    self.last_read = Some(sample_at);
                }
            }
        } else if self.last_read.is_none_or(|at| !(0.0..interval).contains(&(moment - at))) {
            let (bundle, _) = runtime
                .with_lock("range-refresh.lock", false, || runtime.range_usage_local(Some("today"), Some(0.0)))
                .unwrap_or_default();
            let bundle_was_read = bundle.is_some();
            if let Some(bundle) = bundle.filter(|b| crate::devices::range_day(b, &zone).as_deref() == Some(&day)) {
                let (today, outputs) = today_from_bundle(runtime, &day, moment, &bundle, &zone);
                self.today = Some(today);
                if let Some((since, before)) = seeded.as_ref() {
                    average = Some(average_rates(moment - since, before, &outputs));
                }
                self.window.record(moment, &day, outputs);
                if swiftbar && let Some((saved_day, saved_at, saved_outputs)) = self.window.export_baseline() {
                    let outputs_obj: Object = saved_outputs.into_iter().map(|(k, v)| (k, Json::from(v))).collect();
                    runtime.write_json_cache(
                        &runtime.cache_path("hub-swiftbar-rate"),
                        &Json::Object(object! {
                            "schema" => 1,
                            "day" => saved_day,
                            "at" => saved_at,
                            "outputs" => outputs_obj,
                        }),
                    );
                }
            }
            if bundle_was_read {
                self.last_read = Some(moment);
            }
        }
        // Whether this computer is at work comes from its sessions, read at the heartbeat's pace rather than with the
        // usage every 30 s (60 s on battery): a turn begun showed on the Hub's homepage up to a minute late
        // (HUB-READ-1). The usage figures keep their pace.
        let sessions_pace = if swiftbar {
            30.0
        } else if interval > 0.0 {
            (interval / 3.0).max(10.0)
        } else {
            0.0
        };
        if !first_beat {
            runtime.sessions_cached(Some(sessions_pace));
        }
        let mut rates = self.window.snapshot(moment);
        // A SwiftBar run comes minutes after the last: what it says is the average since then, not a moment's step.
        if let Some((output_rate, tool_rates)) = average {
            rates.output_rate = output_rate;
            rates.tool_rates = tool_rates;
        }
        let mut active: BTreeSet<String> = rates.recent_tools.into_iter().collect();
        let mut running = 0;
        let sessions = runtime.read_cache("sessions");
        if let Some(list) = sessions.get("payload").and_then(|p| p.get("sessions")).and_then(Json::as_array) {
            for session in list.iter().filter(|s| s.get("state").and_then(Json::as_str) == Some("running")) {
                running += 1;
                let tool = session.get("module").or_else(|| session.get("tool")).and_then(Json::as_str).unwrap_or("");
                let id = match tool {
                    "ChatGPT" => "codex".into(),
                    other => other.to_ascii_lowercase(),
                };
                if preferences::USAGE.contains(&id.as_str()) {
                    active.insert(id);
                }
            }
        }
        let sync = hub_sync::load_sync_state(Path::new(&runtime.cache_dir));
        let mut packet = object! {
            "device"=>runtime.device_id(), "name"=>runtime.device_name(), "version"=>crate::VERSION,
            "os"=>std::env::consts::OS, "arch"=>std::env::consts::ARCH,
            "sentAt"=>moment,
            "state"=>if running > 0 || !active.is_empty() {"working"} else {"idle"},
            "runningSessions"=>running, "activeTools"=>active.into_iter().collect::<Vec<_>>(),
            "outputRate"=>rates.output_rate, "toolRates"=>rates.tool_rates.into_iter().map(|(k,v)|(k,Json::from(v))).collect::<Object>(),
            "today"=>self.today.as_ref().filter(|v| v.get("day").and_then(Json::as_str)==Some(day.as_str())).cloned(),
            "usageRev"=>sync.get("observedRev").or_else(|| sync.get("usageRev")).cloned(), "live"=>live,
        };
        if self.asks_to_wait(live) {
            packet.insert("wait", true);
        }
        if swiftbar {
            packet.insert("liveReason", "swiftbar");
        }
        let cache = Path::new(&runtime.cache_dir);
        let last_lease_write = &mut self.last_lease_write;
        // What the Hub answered is kept under hub-beat.lock, and only while it is still the Hub configured: the
        // heartbeat may be held up to 19 s for 实时, and a connection changed or removed meanwhile (`configure-hub`,
        // `disconnect`) had its files cleared before the answer came back, which then put the old Hub's version, lease
        // and outcome back (R17-01). `disconnect` clears them under the same lock.
        let (live_mode, next, send_usage) = runtime
            .with_lock("hub-beat.lock", true, || {
                let current = || hub_sync::load_config(state).as_ref() == Some(&cfg);
                if !current() {
                    return Err(String::from(CONFIGURATION_CHANGED));
                }
                let reply = hub_sync::heartbeat(&cfg, packet);
                if !current() {
                    return Err(String::from(CONFIGURATION_CHANGED));
                }
                hub_sync::record_beat(cache, &cfg, reply.as_ref().map(|_| ()).map_err(String::as_str));
                let reply = reply?;
                let live_mode = live && reply.get("mode").and_then(Json::as_str) == Some("live");
                if !swiftbar && last_lease_write.is_none_or(|at| !(0.0..15.0).contains(&(moment - at))) {
                    hub_sync::touch_primary_lease(state, &cfg, moment);
                    *last_lease_write = Some(moment);
                }
                let next = reply.get("next").and_then(Json::integer).map(|v| v.clamp(1, 60) as u64).unwrap_or(fallback);
                // Kept beside the pacing for the panel: only a Hub that says its version opens its board with the key.
                let hub_version = reply.get("hubVersion").and_then(Json::as_str).unwrap_or("");
                hub_sync::note_pacing(cache, &cfg, if live_mode { "live" } else { "normal" }, next, hub_version);
                Ok((live_mode, next, reply.get("sendUsage").and_then(Json::as_bool).unwrap_or(false)))
            })
            .ok_or("Hub heartbeat lock unavailable")??;
        self.live_mode = live_mode;
        self.failures = 0;
        Ok(Instruction { next, send_usage })
    }
}

/// The output each tool wrote between two SwiftBar runs, spread over the time between them; a tool whose count went
/// back (a new day, a pruned log) or that is new since says nothing.
fn average_rates(
    seconds: f64,
    before: &BTreeMap<String, i64>,
    after: &BTreeMap<String, i64>,
) -> (f64, BTreeMap<String, f64>) {
    let mut tools = BTreeMap::new();
    if seconds.is_finite() && seconds >= 1.0 {
        for (tool, now) in after {
            let Some(then) = before.get(tool) else { continue };
            if now > then {
                tools.insert(tool.clone(), (now - then) as f64 / seconds);
            }
        }
    }
    (tools.values().sum(), tools)
}

fn today_from_bundle(
    runtime: &Runtime,
    day: &str,
    moment: f64,
    bundle: &Object,
    zone: &jiff::tz::TimeZone,
) -> (Object, BTreeMap<String, i64>) {
    let selected = preferences::USAGE
        .iter()
        .filter(|key| runtime.module_enabled(key))
        .filter_map(|&key| Some((key.to_owned(), key.to_owned(), bundle.get(key)?.as_object()?.clone())))
        .collect::<Vec<_>>();
    let mut outputs = BTreeMap::new();
    let (mut tokens, mut requests, mut cost) = (0i64, 0i64, None);
    for (tool, part) in dashboard::summary_usage(&selected) {
        let Some(summary) = part.get("usage").and_then(|u| u.get("summary")).and_then(Json::as_object) else {
            continue;
        };
        let count = |key| summary.get(key).and_then(Json::number).unwrap_or(0.0).max(0.0) as i64;
        outputs.insert(tool, count("outputTokens"));
        tokens += count("totalTokens");
        requests += count("requests");
        if let Some(c) = dashboard::summary_cost_value(summary).and_then(Json::number) {
            cost = Some(cost.unwrap_or(0.0) + c);
        }
    }
    let today = build_today_object(day, moment, &outputs, tokens, requests, cost, bundle, zone);
    (today, outputs)
}

#[allow(clippy::too_many_arguments)]
fn build_today_object(
    day: &str,
    moment: f64,
    outputs: &BTreeMap<String, i64>,
    tokens: i64,
    requests: i64,
    cost: Option<f64>,
    bundle: &Object,
    zone: &jiff::tz::TimeZone,
) -> Object {
    let outputs_obj: Object = outputs.iter().map(|(k, &v)| (k.clone(), Json::from(v))).collect();
    let mut today = object! {
        "day" => day,
        "end" => moment,
        "tokens" => tokens,
        "requests" => requests,
        "costUsd" => cost,
        "outputTokens" => outputs.values().sum::<i64>(),
        "outputs" => outputs_obj,
    };
    if let Some(start) = bundle.get("start").and_then(Json::number).filter(|s| s.is_finite() && *s > 0.0) {
        today.insert("start", start);
        today.insert("dayEnd", crate::range_usage::next_local_midnight(start, zone));
        if let Some(tz) = zone.iana_name() {
            today.insert("tz", tz);
        }
    }
    today
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swiftbar_run_says_the_average_output_since_the_last_one() {
        let before = BTreeMap::from([
            ("claude".to_string(), 1_000_i64),
            ("magpie".to_string(), 500),
            ("codex".to_string(), 900),
        ]);
        // Four minutes later: Claude wrote 24,000, Magpie nothing, ChatGPT's count went back (a pruned log), Gemini is new.
        let after = BTreeMap::from([
            ("claude".to_string(), 25_000_i64),
            ("magpie".to_string(), 500),
            ("codex".to_string(), 100),
            ("gemini".to_string(), 7_000),
        ]);
        let (total, tools) = average_rates(240.0, &before, &after);
        assert_eq!(total, 100.0);
        assert_eq!(tools, BTreeMap::from([("claude".to_string(), 100.0)]));
        // Six minutes apart (on battery) still gives a speed; a run less than a second after the last says nothing.
        assert_eq!(average_rates(360.0, &before, &after).0, 24_000.0 / 360.0);
        assert!(average_rates(0.5, &before, &after).1.is_empty());
    }

    #[test]
    fn only_a_reporter_that_keeps_beating_asks_the_hub_to_hold_its_heartbeat() {
        let mut daemon = Reporter::daemon();
        assert!(daemon.asks_to_wait(true));
        assert!(!daemon.asks_to_wait(false), "live declined");
        daemon.live_mode = true;
        assert!(!daemon.asks_to_wait(true), "already live");
        // `agent run --once` and a SwiftBar run send one heartbeat: nothing to hold it for.
        assert!(!Reporter::default().asks_to_wait(true));
    }

    /// A heartbeat held by the Hub it went to (for 实时) and answered after the connection was changed or removed
    /// leaves nothing of that Hub behind: not its version, which would put the upload key on the next Hub's board link,
    /// not its lease, not its outcome (R17-01).
    #[test]
    fn a_heartbeat_answered_after_the_hub_was_changed_or_left_keeps_nothing_of_it() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::{Arc, Condvar, Mutex};
        use std::time::{Duration, Instant};

        // A Hub that holds each heartbeat until it is let go (or the device removed, as the Hub does), then answers it
        // with its version.
        #[derive(Default)]
        struct Fake {
            state: Mutex<(bool, bool)>,
            wake: Condvar,
        }
        impl Fake {
            fn set(&self, heard: bool, go: bool) {
                let mut state = self.state.lock().unwrap();
                state.0 |= heard;
                state.1 |= go;
                self.wake.notify_all();
            }
            fn wait(&self, done: impl Fn(&(bool, bool)) -> bool) {
                let until = Instant::now() + Duration::from_secs(20);
                let mut state = self.state.lock().unwrap();
                while !done(&state) && Instant::now() < until {
                    state = self.wake.wait_timeout(state, Duration::from_millis(100)).unwrap().0;
                }
                assert!(done(&state), "the fake Hub waited in vain");
            }
        }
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
            let body = if head.starts_with("delete ") {
                fake.set(false, true);
                r#"{"deleted":true}"#
            } else {
                fake.set(true, false);
                fake.wait(|go| go.1);
                r#"{"ok":true,"next":10,"mode":"normal","sendUsage":false,"hubVersion":"6.0.99"}"#
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
        let hub = || {
            let fake = Arc::new(Fake::default());
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            std::thread::spawn({
                let fake = fake.clone();
                move || {
                    for stream in listener.incoming().flatten() {
                        let fake = fake.clone();
                        std::thread::spawn(move || serve(&fake, stream));
                    }
                }
            });
            (fake, url)
        };
        let computer = |name: &str, url: &str| {
            let base = std::env::temp_dir().join(format!("starmeter-hub-{name}-{}", crate::runtime::random_hex(8)));
            let (state, cache) = (base.join("state"), base.join("cache"));
            std::fs::create_dir_all(&state).unwrap();
            std::fs::create_dir_all(&cache).unwrap();
            let cfg = hub_sync::HubConfig { url: url.into(), token: "test-token".into(), pull: true, live: true };
            hub_sync::save_config(&state, &cfg).unwrap();
            let mut env = std::collections::HashMap::new();
            env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
            env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
            let runtime = Runtime::new(env, "starmeter");
            // The runtime keeps its caches in a folder of its own under the one given.
            (base, state, std::path::PathBuf::from(&runtime.cache_dir), cfg, runtime)
        };
        let nothing_kept = |state: &Path, cache: &Path| {
            assert!(!cache.join("hub-pacing.json").exists(), "the old Hub's version came back");
            assert!(!cache.join("hub-beat.json").exists(), "the old Hub's heartbeat was noted");
            assert!(!hub_sync::primary_lease_path(state).exists(), "the old Hub's lease came back");
        };

        // Connected to another Hub while the heartbeat was out, as `configure-hub` does it.
        let (fake, url) = hub();
        let (base, state, cache, old, rt) = computer("change", &url);
        let mut reporter = Reporter::daemon();
        std::thread::scope(|scope| {
            let beat = scope.spawn(|| reporter.beat(&rt, 10, false, false));
            fake.wait(|heard| heard.0);
            let next = hub_sync::HubConfig { url: "http://127.0.0.1:9".into(), ..old.clone() };
            hub_sync::save_config(&state, &next).unwrap();
            hub_sync::clear_sync_state(&cache);
            hub_sync::forget_hub_replies(&cache);
            fake.set(false, true);
            assert_eq!(beat.join().unwrap().err().as_deref(), Some(CONFIGURATION_CHANGED));
            nothing_kept(&state, &cache);
            assert!(hub_sync::hub_pacing(&cache, &next).is_empty());
            assert_eq!(hub_sync::beat_state(&cache, &next), (None, None));
        });
        let _ = std::fs::remove_dir_all(&base);

        // Left the Hub while the heartbeat was out: the removal answers it, and nothing comes back after.
        let (fake, url) = hub();
        let (base, state, cache, _, rt) = computer("leave", &url);
        let mut reporter = Reporter::daemon();
        std::thread::scope(|scope| {
            let beat = scope.spawn(|| reporter.beat(&rt, 10, false, false));
            fake.wait(|heard| heard.0);
            hub_sync::disconnect(&rt).expect("left the Hub");
            assert_eq!(beat.join().unwrap().err().as_deref(), Some(CONFIGURATION_CHANGED));
            assert!(hub_sync::load_config(&state).is_none());
            nothing_kept(&state, &cache);
        });
        let _ = std::fs::remove_dir_all(&base);

        // The Hub still configured: what it said is kept, for it.
        let (fake, url) = hub();
        let (base, state, cache, cfg, rt) = computer("stay", &url);
        fake.set(false, true);
        Reporter::daemon().beat(&rt, 10, false, false).expect("the heartbeat went through");
        assert_eq!(hub_sync::hub_pacing(&cache, &cfg).get("hubVersion").and_then(Json::as_str), Some("6.0.99"));
        assert!(hub_sync::beat_state(&cache, &cfg).0.is_some());
        assert!(hub_sync::primary_lease_active(&state, now()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn heartbeat_today_includes_per_tool_outputs_map() {
        let mut outputs = BTreeMap::new();
        outputs.insert("claude".to_string(), 1200_i64);
        outputs.insert("codex".to_string(), 450_i64);
        let bundle = object! { "start" => 1_764_892_800.0 };
        let zone = jiff::tz::TimeZone::get("UTC").unwrap();
        let today = build_today_object("2026-12-05", 1_764_900_000.0, &outputs, 12_000, 4, Some(0.42), &bundle, &zone);
        assert_eq!(today.get("outputTokens").and_then(Json::integer), Some(1650));
        assert_eq!(today.get("tz").and_then(Json::as_str), Some("UTC"));
        let map = today.get("outputs").and_then(Json::as_object).expect("outputs object");
        assert_eq!(map.get("claude").and_then(Json::integer), Some(1200));
        assert_eq!(map.get("codex").and_then(Json::integer), Some(450));
    }

    #[test]
    fn daemon_first_beat_uses_cached_today_and_writes_primary_lease() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 16_384];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = r#"{"ok":true,"next":10,"mode":"normal","sendUsage":false}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            req
        });

        let base = std::env::temp_dir().join(format!("starmeter-hub-daemon-{}", crate::runtime::random_hex(8)));
        let state = base.join("state");
        let cache = base.join("cache");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();

        let mut prefs = crate::preferences::defaults();
        prefs.insert("visible", Json::from(vec!["summary".to_string(), "claude".to_string()]));
        std::fs::write(state.join("preferences.json"), Json::Object(prefs).serialized()).unwrap();
        let cfg =
            hub_sync::HubConfig { url: format!("http://{addr}"), token: "test-token".into(), pull: false, live: true };
        hub_sync::save_config(&state, &cfg).unwrap();

        let mut env = std::collections::HashMap::new();
        env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
        env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
        let rt = Runtime::new(env, "starmeter");
        let moment = now();
        let zone = rt.local_zone();
        let (start, _) = crate::range_usage::range_bounds("today", moment, &zone);
        let payload = object! {
            "range" => "today",
            "start" => start,
            "end" => moment,
            "claude" => object! {
                "summary" => object! {
                    "totalTokens" => 5000,
                    "outputTokens" => 1234,
                    "requests" => 3,
                    "estimatedCostUsd" => 0.25,
                    "coverageRatio" => 1.0,
                },
            },
        };
        let record = object! {
            "schema" => 1,
            "fetchedAt" => moment - 5.0,
            "day" => crate::tally::local_day(moment, &zone),
            "payload" => payload,
        };
        rt.write_json_cache(&rt.cache_path(&rt.range_cache_name(Some("today"))), &Json::Object(record));

        let mut reporter = Reporter::daemon();
        let reply = reporter.beat(&rt, 10, false, false).expect("fast first beat succeeds");
        assert_eq!(reply.next, 10);
        assert!(hub_sync::primary_lease_active(&state, now()), "primary lease written on daemon beat");

        let raw_req = server.join().unwrap();
        let body_str = raw_req.split("\r\n\r\n").nth(1).unwrap_or("");
        let parsed = Json::parse(body_str.as_bytes()).expect("heartbeat json");
        assert_eq!(
            parsed.get("today").and_then(|t| t.get("outputTokens")).and_then(Json::integer),
            Some(1234),
            "first beat must carry cached today figures immediately without rescanning"
        );
        assert_eq!(parsed.get("live").and_then(Json::as_bool), Some(true));
        assert_eq!(parsed.get("wait").and_then(Json::as_bool), Some(true), "a reporter that keeps beating may wait");
        assert_eq!(parsed.get("liveReason"), None);

        let _ = std::fs::remove_dir_all(&base);
    }
}
