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

#[derive(Default)]
pub struct Reporter {
    window: RateWindow,
    last_read: Option<f64>,
    today: Option<Object>,
    live_mode: bool,
    failures: usize,
    fast_first_beat: bool,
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
        Self { fast_first_beat: true, ..Self::default() }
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
        if swiftbar && self.last_read.is_none() {
            let saved = runtime.read_cache("hub-swiftbar-rate");
            if let (Some(saved_day), Some(saved_at), Some(map)) = (
                saved.get("day").and_then(Json::as_str),
                saved.get("at").and_then(Json::number),
                saved.get("outputs").and_then(Json::as_object),
            ) && saved_day == day
                && saved_at.is_finite()
                && moment > saved_at
                && moment - saved_at <= 300.0
            {
                let prev_outputs: BTreeMap<String, i64> =
                    map.iter().filter_map(|(k, v)| Some((k.clone(), v.integer()?.max(0)))).collect();
                self.window.seed_baseline(saved_day, saved_at, prev_outputs);
            }
        }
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
                let (today, outputs) = today_from_bundle(runtime, &day, sample_at, bundle, &zone);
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
            runtime.sessions_cached(Some(if swiftbar { 30.0 } else { interval }));
            if bundle_was_read {
                self.last_read = Some(moment);
            }
        }
        let rates = self.window.snapshot(moment);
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
            "state"=>if running > 0 || !active.is_empty() {"working"} else {"idle"},
            "runningSessions"=>running, "activeTools"=>active.into_iter().collect::<Vec<_>>(),
            "outputRate"=>rates.output_rate, "toolRates"=>rates.tool_rates.into_iter().map(|(k,v)|(k,Json::from(v))).collect::<Object>(),
            "today"=>self.today.as_ref().filter(|v| v.get("day").and_then(Json::as_str)==Some(day.as_str())).cloned(),
            "usageRev"=>sync.get("observedRev").or_else(|| sync.get("usageRev")).cloned(), "live"=>live,
        };
        if swiftbar {
            packet.insert("liveReason", "swiftbar");
        }
        let reply = runtime
            .with_lock("hub-beat.lock", true, || {
                if hub_sync::load_config(state).as_ref() != Some(&cfg) {
                    return Err("Hub configuration changed".into());
                }
                hub_sync::heartbeat(&cfg, packet)
            })
            .ok_or("Hub heartbeat lock unavailable")??;
        self.live_mode = live && reply.get("mode").and_then(Json::as_str) == Some("live");
        self.failures = 0;
        if !swiftbar && self.last_lease_write.is_none_or(|at| !(0.0..15.0).contains(&(moment - at))) {
            hub_sync::touch_primary_lease(state, &cfg, moment);
            self.last_lease_write = Some(moment);
        }
        let next = reply.get("next").and_then(Json::integer).map(|v| v.clamp(1, 60) as u64).unwrap_or(fallback);
        let mode = if self.live_mode { "live" } else { "normal" };
        let previous = runtime.read_cache("hub-pacing");
        if previous.get("mode").and_then(Json::as_str) != Some(mode)
            || previous.get("next").and_then(Json::integer) != Some(next as i64)
        {
            runtime.write_json_cache(
                &runtime.cache_path("hub-pacing"),
                &Json::Object(object! { "schema" => 1, "mode" => mode, "next" => next as i64 }),
            );
        }
        Ok(Instruction { next, send_usage: reply.get("sendUsage").and_then(Json::as_bool).unwrap_or(false) })
    }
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
        assert_eq!(parsed.get("liveReason"), None);

        let _ = std::fs::remove_dir_all(&base);
    }
}
