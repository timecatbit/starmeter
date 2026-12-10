//! The standalone app's data: starmeter-core in this process. The app is the core's desktop host: it answers the
//! core's questions with its own dialogs, takes over its refreshes (one background queue), saves the range on screen
//! and the connection settings, and tells it whether the panel is open so closed panels refresh less often.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use starmeter_core::desktop::{self, Shell};
use starmeter_core::host::{self, DesktopHost, Host, HostFailure, connections, terminal_jobs};
use starmeter_core::json::{Json, Object};
use starmeter_core::runtime::{Runtime, now};
use starmeter_core::{discovery, files};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::host as shell;
#[cfg(target_os = "macos")]
use crate::macos;

/// Minimal cache subset needed to render the 会话 row: only `sessions` and `exchange_rate` instead of all ~25 caches (R10-9).
fn sessions_data(runtime: &Runtime) -> Object {
    let mut data = Object::new();
    for (name, ttl) in [("sessions", 30.0), ("exchange_rate", 86400.0)] {
        let (payload, error) = runtime.cache_result(&runtime.read_cache(name), ttl);
        data.insert(name, payload.map(Json::Object).unwrap_or(Json::Null));
        data.insert(format!("{name}_error"), error.map(Json::from).unwrap_or(Json::Null));
    }
    data
}

/// 会话's row with its figures in `range`, as the panel draws it.
fn sessions_row(runtime: &Runtime, range: &str) -> Json {
    runtime.render(|| {
        let data = sessions_data(runtime);
        let lines = runtime.sessions_lines_in(&data, &runtime.currency_unit(&data), range);
        starmeter_core::panel_snapshot::panel_entries(&lines).into_iter().next().unwrap_or(Json::Null)
    })
}

/// 会话 on /api/live: today's row, when each session's latest turn began, and which running sessions' active turn has
/// not yet recorded its first request (so the UI does not mislabel the previous turn's metrics as "本轮").
fn live_sessions(runtime: &Runtime) -> (Value, serde_json::Map<String, Value>, Vec<String>) {
    let mut turns = serde_json::Map::new();
    let mut pending = Vec::new();
    if !runtime.module_enabled("sessions") {
        return (Value::Null, turns, pending);
    }
    if let Some(sessions) = runtime
        .read_cache("sessions")
        .get("payload")
        .and_then(|payload| payload.get("sessions"))
        .and_then(Json::as_array)
    {
        for session in sessions {
            let id = session.get("id").and_then(Json::as_str);
            let first = session.get("turns").and_then(Json::as_array).and_then(|turns| turns.first());
            let began = first.and_then(|turn| turn.get("at")).and_then(Json::number);
            if let (Some(id), Some(began)) = (id, began) {
                turns.insert(id.to_string(), serde_json::json!(began));
            }
            if let Some(id) = id
                && session.get("state") == Some(&Json::from("running"))
                && first.is_some_and(|turn| turn.get("requests").and_then(Json::number).unwrap_or(0.0) == 0.0)
            {
                pending.push(id.to_string());
            }
        }
    }
    (to_value(sessions_row(runtime, "today")), turns, pending)
}

/// Whether the panel is on screen, for the core's refresh cadence.
pub static PANEL_OPEN: AtomicBool = AtomicBool::new(false);
/// Whether the panel is currently pinned (live mode).
pub static PANEL_PINNED: AtomicBool = AtomicBool::new(false);
/// When the panel last opened or closed, or the computer woke, in seconds since the app started: an automatic update
/// waits until three minutes after. 0 is the app's start, which is someone at the computer too (R15-02: it was 0 on the
/// wall clock, and an update could start at launch, or the moment a laptop was opened, before its network was back).
static PANEL_CHANGED: AtomicU64 = AtomicU64::new(0);
/// The app's start, on a clock that setting the computer's time doesn't move (the wall clock set back would have
/// kept the panel from ever having been closed long enough).
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);
/// How long the panel stays closed before an update may restart the app.
const QUIET_AFTER: u64 = 180;

fn since_start() -> u64 {
    STARTED.elapsed().as_secs()
}

/// The panel opened or closed, or the computer woke: someone is at it, and an automatic update waits three minutes
/// from now.
pub fn note_presence() {
    PANEL_CHANGED.store(since_start(), Ordering::SeqCst);
}

/// Three minutes since the last sign of someone at the app (`changed`), at `at`, both in seconds since its start.
fn settled(changed: u64, at: u64) -> bool {
    at.saturating_sub(changed) >= QUIET_AFTER
}
/// When a phone last read the homepage (在手机上看), in seconds: for a minute after, the core keeps the open panel's
/// pace, so a monitor's status or an account's figure is current on the phone too.
pub static PHONE_READ: AtomicU64 = AtomicU64::new(0);

pub fn phone_active() -> bool {
    (now() as u64).saturating_sub(PHONE_READ.load(Ordering::SeqCst)) < 60
}

pub fn watched() -> bool {
    PANEL_OPEN.load(Ordering::SeqCst) || phone_active()
}

fn clock_wake() -> &'static (Mutex<u64>, Condvar) {
    static WAKE: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();
    WAKE.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

/// Wakes the background clock immediately when the panel opens or a web viewer connects.
/// Uses a generation counter so a wakeup arriving outside `wait_timeout` is never lost.
pub fn wake_clock() {
    let (lock, wake) = clock_wake();
    let mut generation = lock.lock().expect("the clock lock");
    *generation = generation.wrapping_add(1);
    wake.notify_all();
}

/// Work waiting for the background, merged while it waits: one range read, the key checks asked for, one refresh.
/// Range reads and key checks are local and quick; a refresh may wait on the network, so it has its own thread and a
/// range switch never queues behind it.
#[derive(Default)]
struct Jobs {
    range: bool,
    /// The range menu is open: its ranges read ahead (prefetch_ranges), after any range picked.
    prefetch: bool,
    tests: Vec<(String, String)>,
    refresh: bool,
    /// Back from sleep: before the refresh, what failed meanwhile is read again now (see retry_after_wake).
    after_wake: bool,
}

pub struct Engine {
    app: AppHandle,
    resources: String,
    runtime: RwLock<Arc<Runtime>>,
    /// One render at a time: a render reads the settings once and keeps them for its length.
    rendering: Mutex<()>,
    jobs: Mutex<Jobs>,
    wake: Condvar,
    hub_generation: Mutex<u64>,
    hub_wake: Condvar,
    hub_started: std::sync::atomic::AtomicBool,
}

fn to_value(json: Json) -> Value {
    // Convert starmeter_core::json::Json directly to serde_json::Value without intermediate string round-trip (PERF-6).
    match json {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(b),
        Json::Int(n) => Value::Number(n.into()),
        Json::Double(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        Json::String(s) => Value::String(s),
        Json::Array(items) => Value::Array(items.into_iter().map(to_value).collect()),
        Json::Object(entries) => {
            let mut map = serde_json::Map::with_capacity(entries.len());
            for (k, v) in entries {
                map.insert(k, to_value(v));
            }
            Value::Object(map)
        }
    }
}

/// Where the app's lib/ (price tables) and assets/ (logos) are: the bundle's resources; in a source checkout the core
/// also looks up to three folders above, where the repository's own are. Failing that, the program's own folder: the
/// build's folder is not written into the program, which is installed elsewhere.
fn resources(app: &AppHandle) -> String {
    app.path()
        .resource_dir()
        .ok()
        .or_else(|| std::env::current_exe().ok()?.parent().map(Path::to_path_buf))
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl Engine {
    pub fn new(app: &AppHandle) -> Arc<Self> {
        let resources = resources(app);
        let engine = Arc::new(Engine {
            app: app.clone(),
            resources: resources.clone(),
            runtime: RwLock::new(Arc::new(Runtime::from_process())),
            rendering: Mutex::new(()),
            jobs: Mutex::new(Jobs::default()),
            wake: Condvar::new(),
            hub_generation: Mutex::new(0),
            hub_wake: Condvar::new(),
            hub_started: Default::default(),
        });
        engine.rebuild();
        let quick = engine.clone();
        std::thread::Builder::new()
            .name("starmeter-range".into())
            .spawn(move || quick.work(false))
            .expect("the range thread");
        let slow = engine.clone();
        std::thread::Builder::new()
            .name("starmeter-refresh".into())
            .spawn(move || slow.work(true))
            .expect("the refresh thread");
        engine
    }

    /// A fresh runtime: after connection settings changed, the environment (config.local.sh, config.local.json) is read again.
    pub fn rebuild(self: &Arc<Self>) {
        let environment: HashMap<String, String> =
            desktop::environment(Shell::current(), std::env::vars().collect(), &self.resources);
        let argv0 = std::env::args().next().unwrap_or_else(|| "starmeter".into());
        let mut runtime = Runtime::new(environment, &argv0);
        // The price tables where this runtime's environment says they are (the bundle's lib/), and the copies the daily
        // update leaves. The runtime the engine started with guessed them from the program's own folder (on a .deb,
        // /usr/bin/lib, where there are none), and the folders, set only once, kept that guess: every model unpriced.
        starmeter_core::pricing::set_folders(vec![
            starmeter_core::runtime::lib_directory(&runtime.plugin).into(),
            format!("{}/pricing", runtime.state_dir).into(),
        ]);
        runtime.host =
            Arc::new(AppHost { app: self.app.clone(), state: runtime.state_dir.clone(), engine: Arc::downgrade(self) });
        runtime.host_cadence = Some(Box::new(|| (watched(), false)));
        *self.runtime.write().expect("the runtime lock") = Arc::new(runtime);
        if self.runtime().hub_configured() && !self.hub_started.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let engine = self.clone();
            std::thread::spawn(move || engine.hub_loop());
        }
        self.wake_hub();
    }

    fn wake_hub(&self) {
        *self.hub_generation.lock().expect("Hub clock") += 1;
        self.hub_wake.notify_all();
    }

    fn hub_loop(self: Arc<Self>) {
        use starmeter_core::{hub_reporter::Reporter, hub_sync};
        use std::time::{Duration, Instant};
        struct ResetGuard(Arc<Engine>);
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                self.0.hub_started.store(false, std::sync::atomic::Ordering::Release);
            }
        }
        let _guard = ResetGuard(self.clone());
        let (tx, rx) = std::sync::mpsc::sync_channel::<(Arc<Runtime>, bool)>(1);
        let app = self.app.clone();
        std::thread::spawn(move || {
            while let Ok((runtime, force)) = rx.recv() {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hub_sync::sync_report(&runtime, force)))
                {
                    Ok(Ok(count)) => {
                        if force || count > 0 {
                            crate::data::changed(&app);
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(panic) => eprintln!("starmeter hub sync panicked: {}", panic_message(&panic)),
                }
            }
        });
        let mut reporter = Reporter::daemon();
        let mut previous = std::sync::Weak::new();
        let mut last_check = None;
        let mut needs_initial_sync = false;
        loop {
            let generation = *self.hub_generation.lock().expect("Hub clock");
            let runtime = self.runtime();
            let started = Instant::now();
            let next = if runtime.hub_configured() {
                if !previous.ptr_eq(&Arc::downgrade(&runtime)) {
                    reporter = Reporter::daemon();
                    previous = Arc::downgrade(&runtime);
                    last_check = None;
                    needs_initial_sync = true;
                }
                let beat_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    reporter.beat(&runtime, 10, false, false)
                }));
                if let Ok(outcome) = &beat_result {
                    hub_sync::record_beat(
                        Path::new(&runtime.cache_dir),
                        outcome.as_ref().map(|_| ()).map_err(String::as_str),
                    );
                }
                Some(match beat_result {
                    Ok(Ok(reply)) => {
                        let force_sync = reply.send_usage || needs_initial_sync;
                        if (force_sync || last_check.is_none_or(|t: Instant| t.elapsed().as_secs() >= 60))
                            && tx.try_send((runtime, force_sync)).is_ok()
                        {
                            last_check = Some(started);
                            needs_initial_sync = false;
                        }
                        reply.next
                    }
                    Ok(Err(_)) => reporter.retry_delay(),
                    Err(panic) => {
                        eprintln!("starmeter hub heartbeat panicked: {}", panic_message(&panic));
                        reporter = Reporter::daemon();
                        reporter.retry_delay()
                    }
                })
            } else {
                None
            };
            let clock = self.hub_generation.lock().expect("Hub clock");
            if let Some(next) = next {
                drop(self.hub_wake.wait_timeout_while(
                    clock,
                    Duration::from_secs(next).saturating_sub(started.elapsed()),
                    |n| *n == generation,
                ));
            } else {
                drop(self.hub_wake.wait_while(clock, |n| *n == generation));
            }
        }
    }

    pub fn release_hub_lease(&self) {
        starmeter_core::hub_sync::release_primary_lease(Path::new(&self.runtime().state_dir));
    }

    pub fn runtime(&self) -> Arc<Runtime> {
        self.runtime.read().expect("the runtime lock").clone()
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(s) = payload.downcast_ref::<&str>() {
        s
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.as_str()
    } else {
        "unknown panic"
    }
}

impl Engine {
    /// First launch: choose the modules found on this machine, as 5.x's first run did. Every launch: an update this
    /// app handed over is settled before the panel first shows its row, not after the first read, which can take a
    /// while (R17-02).
    pub fn prepare(&self) {
        let runtime = self.runtime();
        if !Path::new(&format!("{}/preferences.json", runtime.state_dir)).exists() {
            discovery::initialize(&runtime.state_dir, &runtime.detected_modules());
        }
        runtime.settle_own_update();
        self.queue(|jobs| jobs.refresh = true);
    }

    pub fn snapshot(&self) -> Value {
        let runtime = self.runtime();
        let _turn = self.rendering.lock().expect("the render lock");
        let value = runtime.render(|| runtime.panel_snapshot(&runtime.cached_data(), None, None, now()));
        // Each snapshot notes its range, so while a new range is read the last one stays on screen.
        let range =
            value.get("dashboard").and_then(|dashboard| dashboard.get("rangeKey")).cloned().unwrap_or(Json::Null);
        let mut note = Object::new();
        note.insert("schema", 1);
        let mut dashboard = Object::new();
        dashboard.insert("rangeKey", range);
        note.insert("dashboard", Json::Object(dashboard));
        runtime.write_json_cache(&runtime.cache_path("panel-view"), &Json::Object(note));
        to_value(Json::Object(value))
    }

    /// Today's figures for the last minutes' live readings (phone.rs keeps them from the start), from the cache only:
    /// never a read of the logs, rendered only when today's cache was written again since `seen` (its fetchedAt), and
    /// none while a render is under way (a refresh, the panel's own drawing: the reading waits for the next turn, it
    /// doesn't hold them up). Returns the new fetchedAt so the caller advances `seen` only after storing (STAGE-14, R10-9).
    pub fn today_cached(&self, seen: f64) -> Option<(Value, f64)> {
        let runtime = self.runtime();
        let _turn = self.rendering.try_lock().ok()?;
        let mut next = seen;
        today_from_cache(&runtime, &mut next).map(|value| (value, next))
    }

    /// 会话 as cached, when the render lock is free: None if busy, Some(None) if unchanged since `seen`/`was_on`,
    /// Some(Some(Null)) when off the homepage, or Some(Some(entry)) when changed (R10-9).
    pub fn sessions_cached_if_free(&self, seen: &mut f64, was_on: &mut Option<bool>) -> Option<Option<Value>> {
        let runtime = self.runtime();
        let _turn = self.rendering.try_lock().ok()?;
        let enabled = runtime.module_enabled("sessions");
        if !enabled {
            return if *was_on == Some(false) {
                Some(None)
            } else {
                *was_on = Some(false);
                *seen = 0.0;
                Some(Some(Value::Null))
            };
        }
        let stamp = runtime.read_cache("sessions").get("fetchedAt").and_then(Json::python_float).unwrap_or(0.0);
        if *was_on == Some(true) && stamp == *seen {
            return Some(None);
        }
        let entry = to_value(sessions_row(&runtime, "today"));
        *was_on = Some(true);
        *seen = stamp;
        Some(Some(entry))
    }

    /// Whether 会话 is on the homepage: the last minutes given carry its sessions only then.
    pub fn sessions_on(&self) -> bool {
        self.runtime().module_enabled("sessions")
    }

    /// One range's dashboard without changing the one on screen; reads it if the cache has none.
    pub fn dashboard(&self, range: &str) -> Value {
        self.dashboard_grouped(range, None)
    }

    /// The dashboard for a range with the cards grouped as asked (a phone's own choice), the computer's grouping when
    /// none is.
    pub fn dashboard_grouped(&self, range: &str, group: Option<&str>) -> Value {
        let runtime = self.runtime();
        let loaded = runtime.range_with_devices(range);
        let _turn = self.rendering.lock().expect("the render lock");
        let value = runtime.render(|| runtime.range_dashboard(range, group, loaded, now()));
        to_value(Json::Object(value))
    }

    /// The dashboard for a range from cache alone (never running an unlocked `range_usage`), used by live ticks.
    fn dashboard_cached(&self, range: &str, group: Option<&str>) -> Value {
        let runtime = self.runtime();
        let loaded = runtime.range_cached_with_devices(range);
        if loaded.0.is_none() {
            return self.dashboard_grouped(range, group);
        }
        let _turn = self.rendering.lock().expect("the render lock");
        let value = runtime.render(|| runtime.range_dashboard(range, group, loaded, now()));
        to_value(Json::Object(value))
    }

    /// The 会话 row with its figures and note in `range`, for a phone that chose another range than this computer.
    /// 会话 for today as cached (nothing read again), none while it is off the homepage: what a phone's last minutes keep.
    pub fn sessions_now(&self) -> Value {
        let runtime = self.runtime();
        let _turn = self.rendering.lock().expect("the render lock");
        live_sessions(&runtime).0
    }

    pub fn sessions_entry(&self, range: &str) -> Value {
        let runtime = self.runtime();
        let _turn = self.rendering.lock().expect("the render lock");
        to_value(sessions_row(&runtime, range))
    }

    /// A phone watching 网页版's live view: sessions refreshed independently first (never blocked behind a slow range
    /// read), then today's local usage logs re-indexed (skipping blocking remote HTTP sources), paced by the user's
    /// chosen `pinInterval` (1–5s) so two viewers share a reading.
    pub fn live(&self) -> Value {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let runtime = self.runtime();
        let interval: u64 = 2;
        let gate_ms = (interval * 1000).saturating_sub(250).max(750);
        let reuse = (interval as f64 * 0.5).clamp(0.5, 2.5);
        let moment = now();
        let millis = (moment * 1000.0) as u64;
        let last = LAST.load(Ordering::SeqCst);
        if millis.saturating_sub(last) >= gate_ms
            && LAST.compare_exchange(last, millis, Ordering::SeqCst, Ordering::SeqCst).is_ok()
        {
            if runtime.module_enabled("sessions") {
                runtime.sessions_cached(Some(reuse));
            }
            // Busy with another read of the ranges (a refresh, the panel's own tick): what is cached serves. Use
            // local-only indexing so OpenCodex/Cursor network timeouts never stall live updates for 12-24 seconds.
            let _ = runtime.with_lock("range-refresh.lock", false, || {
                runtime.range_usage_local(Some("today"), Some(reuse));
            });
        }
        let (sessions, turns, pending) = {
            let _turn = self.rendering.lock().expect("the render lock");
            live_sessions(&runtime)
        };
        serde_json::json!({
            "at": moment,
            "interval": interval,
            "dashboard": self.dashboard_cached("today", Some("tool")),
            "sessions": sessions,
            "turns": turns,
            "pending": pending,
        })
    }

    pub fn menu_bar_text(&self) -> String {
        let runtime = self.runtime();
        // Fast path for the default "none" (只显示星星): skip render lock & ~25 cache file reads (PERF-6).
        if runtime.settings().get("menuBar").and_then(Json::as_str).unwrap_or("none") == "none" {
            return String::new();
        }
        let _turn = self.rendering.lock().expect("the render lock");
        runtime.render(|| runtime.menu_bar_value(Some(&runtime.cached_data())))
    }

    /// Runs an action as the core names it. Blocking (it may ask the user), so it runs off the main thread.
    pub fn act(self: &Arc<Self>, action: &[String]) -> Result<Option<Value>, String> {
        let Some((name, rest)) = action.split_first() else { return Err("invalid action".into()) };
        let runtime = self.runtime();
        runtime.run_action(name, rest).map_err(|error| error.0)?;
        let preferences =
            PREFERENCE_ACTIONS.contains(&name.as_str()).then(|| to_value(runtime.presentation_settings()));
        // Connection settings live in the environment the runtime was made with.
        if CONNECTION_ACTIONS.contains(&name.as_str()) {
            self.rebuild();
        }
        // The macOS app queues its own reads after an action (the core leaves them to it); other shells are asked by
        // the core and the queue merges a repeat.
        // Pure presentation/grouping preferences need no background network/disk refresh (PERF-6).
        match name.as_str() {
            "set-range" => self.queue(|jobs| jobs.range = true),
            "prefetch-ranges" => self.queue(|jobs| jobs.prefetch = true),
            "configure-hub" | "clear-hub" | "set-hub-live" | "refresh-live" | "set-collapse" | "set-expanded"
            | "set-theme" | "set-appearance" | "set-group" | "set-device-scope" | "move-module"
            | "reset-module-order" => {}
            _ => self.queue(|jobs| jobs.refresh = true),
        }
        Ok(preferences)
    }

    /// The periodic read: what is due, at most four sources at a time; the core keeps its own locks.
    pub fn refresh(&self) {
        self.queue(|jobs| jobs.refresh = true);
    }

    /// The refresh after a sleep, once the network is back.
    pub fn refresh_after_wake(&self) {
        self.wake_hub();
        self.queue(|jobs| {
            jobs.after_wake = true;
            jobs.refresh = true;
        });
    }

    fn queue(&self, change: impl FnOnce(&mut Jobs)) {
        change(&mut self.jobs.lock().expect("the job lock"));
        self.wake.notify_all();
    }

    /// One lane of the background: the refresh (slow) or the range reads and key checks (quick).
    fn work(self: Arc<Self>, slow: bool) {
        loop {
            let (range, tests, refresh, after_wake, prefetch) = {
                let mut jobs = self.jobs.lock().expect("the job lock");
                while if slow { !jobs.refresh } else { !jobs.range && jobs.tests.is_empty() && !jobs.prefetch } {
                    jobs = self.wake.wait(jobs).expect("the job lock");
                }
                if slow {
                    jobs.refresh = false;
                    (false, Vec::new(), true, std::mem::take(&mut jobs.after_wake), false)
                } else {
                    (
                        std::mem::take(&mut jobs.range),
                        std::mem::take(&mut jobs.tests),
                        false,
                        false,
                        std::mem::take(&mut jobs.prefetch),
                    )
                }
            };
            let runtime = self.runtime();
            for (provider, id) in tests {
                let _ = runtime.test_api_key(&provider, &id);
                crate::data::changed(&self.app);
            }
            if range {
                runtime.refresh_usage_range(true);
                crate::data::changed(&self.app);
            }
            if prefetch {
                // A range picked meanwhile is read first: the reading ahead stops for it.
                runtime.prefetch_ranges(&|| self.jobs.lock().map(|jobs| jobs.range).unwrap_or(false));
            }
            if after_wake {
                runtime.retry_after_wake();
            }
            if refresh && (runtime.background_refresh(true) || after_wake) {
                crate::data::changed(&self.app);
            }
        }
    }
}

/// Actions whose receipt carries the display preferences (5.x's RECEIPT_ACTIONS).
const PREFERENCE_ACTIONS: [&str; 9] = [
    "set-module",
    "set-appearance",
    "set-theme",
    "reset-modules",
    "set-collapse",
    "set-expanded",
    "detect-modules",
    "move-module",
    "reset-module-order",
];

/// Actions that change the connection settings the runtime read at its start.
const CONNECTION_ACTIONS: [&str; 15] = [
    "configure-hub",
    "clear-hub",
    "set-hub-live",
    "configure-connection",
    "clear-connection",
    "choose-source",
    "auto-source",
    "choose-client-home",
    "reset-client-connection",
    "set-proxy-address",
    "choose-admin-token",
    "add-api-key",
    "remove-api-key",
    "rename-api-key",
    "set-claude-local",
];

/// The core's questions, notices and files, answered by the app's own dialogs; refreshes go to the engine's queue.
struct AppHost {
    app: AppHandle,
    state: String,
    engine: std::sync::Weak<Engine>,
}

impl Host for AppHost {
    // Questions go to the panel first, answered under the row that asked; a system dialog only when it is closed.
    fn confirm(&self, message: &str, detail: &str, accept: &str) -> bool {
        let question = serde_json::json!({"kind": "confirm", "title": message, "detail": detail, "accept": accept});
        match crate::ask::ask(&self.app, question) {
            Some(answer) => answer.as_bool().unwrap_or(false),
            None => shell::confirm_now(&self.app, message, detail, accept),
        }
    }

    fn text_dialog(&self, message: &str, value: &str, hidden: bool, title: &str) -> Option<String> {
        let question =
            serde_json::json!({"kind": "text", "title": title, "detail": message, "value": value, "hidden": hidden});
        if let Some(answer) = crate::ask::ask(&self.app, question) {
            return answer.as_str().map(String::from);
        }
        #[cfg(target_os = "macos")]
        {
            let (message, value, title) = (message.to_owned(), value.to_owned(), title.to_owned());
            macos::on_main(&self.app, move || macos::prompt(&title, &message, &value, hidden)).flatten()
        }
        #[cfg(not(target_os = "macos"))]
        {
            // Tauri has no text field dialog yet on Windows and Linux; say so instead of failing silently.
            let _ = (value, hidden);
            self.error(
                title,
                &format!("{message}\n\n这一步需要输入文字，Windows 和 Linux 版还不支持，请编辑高级配置文件。"),
            );
            None
        }
    }

    fn form_dialog(
        &self,
        title: &str,
        detail: &str,
        fields: &[starmeter_core::host::FormField],
        accept: &str,
    ) -> Option<std::collections::HashMap<String, String>> {
        let field_list: Vec<Value> = fields
            .iter()
            .map(|f| {
                serde_json::json!({
                    "key": f.key,
                    "label": f.label,
                    "value": f.value,
                    "placeholder": f.placeholder,
                    "hidden": f.hidden,
                })
            })
            .collect();
        let question = serde_json::json!({
            "kind": "form",
            "title": title,
            "detail": detail,
            "accept": accept,
            "fields": field_list,
        });
        if let Some(answer) = crate::ask::ask(&self.app, question) {
            let obj = answer.as_object()?;
            return Some(
                fields
                    .iter()
                    .map(|f| (f.key.clone(), obj.get(&f.key).and_then(Value::as_str).unwrap_or("").to_string()))
                    .collect(),
            );
        }
        // Fallback when panel is closed: sequential native text dialogs.
        let mut out = std::collections::HashMap::with_capacity(fields.len());
        for field in fields {
            let prompt = if field.placeholder.is_empty() {
                field.label.clone()
            } else {
                format!("{}（{}）", field.label, field.placeholder)
            };
            let val = self.text_dialog(&prompt, &field.value, field.hidden, &field.label)?;
            out.insert(field.key.clone(), val);
        }
        Some(out)
    }

    fn choose(&self, title: &str, prompt: &str, first: (&str, &str), second: (&str, &str)) -> Option<String> {
        let question = serde_json::json!({"kind": "choice", "title": title, "detail": prompt,
            "options": [[first.0, first.1], [second.0, second.1]]});
        if let Some(answer) = crate::ask::ask(&self.app, question) {
            return answer.as_str().filter(|value| [first.1, second.1].contains(value)).map(String::from);
        }
        #[cfg(target_os = "macos")]
        {
            let (title, prompt, a, b) = (title.to_owned(), prompt.to_owned(), first.0.to_owned(), second.0.to_owned());
            let picked = macos::on_main(&self.app, move || macos::choose(&title, &prompt, &a, &b)).flatten()?;
            Some(if picked == 0 { first.1 } else { second.1 }.to_owned())
        }
        #[cfg(not(target_os = "macos"))]
        {
            use tauri_plugin_dialog::{MessageDialogButtons, MessageDialogResult};
            let answer = self
                .app
                .dialog()
                .message(prompt)
                .title(title)
                .buttons(MessageDialogButtons::YesNoCancelCustom(first.0.into(), second.0.into(), "取消".into()))
                .blocking_show_with_result();
            match answer {
                MessageDialogResult::Custom(label) if label == first.0 => Some(first.1.to_owned()),
                MessageDialogResult::Custom(label) if label == second.0 => Some(second.1.to_owned()),
                MessageDialogResult::Yes => Some(first.1.to_owned()),
                MessageDialogResult::No => Some(second.1.to_owned()),
                _ => None,
            }
        }
    }

    // The system's own pickers: the panel stays open, below them, and comes back after.
    fn choose_path(&self, message: &str, folder: bool) -> Option<String> {
        // AppKit's own work on the main thread: this runs on a worker.
        #[cfg(target_os = "macos")]
        macos::on_main(&self.app, macos::activate);
        crate::panel::step_aside(&self.app, true);
        let dialog = self.app.dialog().file().set_title(message);
        let picked = if folder { dialog.blocking_pick_folder() } else { dialog.blocking_pick_file() };
        crate::panel::step_aside(&self.app, false);
        picked.and_then(|path| path.into_path().ok()).map(|path| path.to_string_lossy().into_owned())
    }

    fn save_path(&self, message: &str, name: &str) -> Option<String> {
        // AppKit's own work on the main thread: this runs on a worker.
        #[cfg(target_os = "macos")]
        macos::on_main(&self.app, macos::activate);
        crate::panel::step_aside(&self.app, true);
        let mut dialog = self.app.dialog().file().set_title(message).set_file_name(name);
        if let Ok(desktop) = self.app.path().desktop_dir() {
            dialog = dialog.set_directory(desktop);
        }
        let picked = dialog.blocking_save_file();
        crate::panel::step_aside(&self.app, false);
        picked.and_then(|path| path.into_path().ok()).map(|path| path.to_string_lossy().into_owned())
    }

    fn error(&self, title: &str, detail: &str) {
        if !crate::ask::tell(&self.app, title, detail) {
            shell::alert_now(&self.app, title, detail);
        }
    }

    fn notify(&self, message: &str, subtitle: &str) {
        shell::notify(&self.app, subtitle, message);
    }

    fn open_local(&self, path: &str, text: bool) -> Result<(), HostFailure> {
        #[cfg(target_os = "macos")]
        {
            let mut command = std::process::Command::new("/usr/bin/open");
            if text {
                command.arg("-t");
            }
            command
                .arg(path)
                .status()
                .ok()
                .filter(|status| status.success())
                .map(|_| ())
                .ok_or_else(|| HostFailure("open failed".into()))
        }
        #[cfg(not(target_os = "macos"))]
        {
            use tauri_plugin_opener::OpenerExt;
            let _ = text;
            self.app.opener().open_path(path, None::<&str>).map_err(|error| HostFailure(error.to_string()))
        }
    }

    fn copy(&self, text: &str) {
        #[cfg(target_os = "macos")]
        {
            use std::io::Write;
            if let Ok(mut child) =
                std::process::Command::new("/usr/bin/pbcopy").stdin(std::process::Stdio::piped()).spawn()
            {
                if let Some(mut input) = child.stdin.take() {
                    let _ = input.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            let _ = self.app.clipboard().write_text(text);
        }
    }

    fn desktop(&self) -> Option<&dyn DesktopHost> {
        Some(self)
    }
}

impl DesktopHost for AppHost {
    fn save_overrides(&self, values: &[(String, String)]) -> Result<(), HostFailure> {
        if cfg!(target_os = "macos") {
            connections::write_overrides(&self.state, values).map_err(|error| {
                HostFailure(match error {
                    starmeter_core::preferences::Error::Invalid(reason) => reason.to_owned(),
                    starmeter_core::preferences::Error::Write(failure) => failure.0,
                })
            })
        } else {
            desktop::save_json_overrides(&self.state, values)
        }
    }

    fn config_file(&self) -> String {
        if cfg!(target_os = "macos") {
            connections::ensure_file(&self.state).unwrap_or_else(|_| format!("{}/config.local.sh", self.state))
        } else {
            desktop::config_file(&self.state)
        }
    }

    /// The Claude app where there is one (macOS, Windows), else Claude on the web, where the same account shows its
    /// usage; said when neither opens.
    fn open_claude(&self) {
        #[cfg(target_os = "macos")]
        if std::process::Command::new("/usr/bin/open")
            .args(["-a", "Claude"])
            .status()
            .is_ok_and(|status| status.success())
        {
            return;
        }
        #[cfg(windows)]
        if let Some(claude) = std::env::var_os("LOCALAPPDATA")
            .map(|folder| Path::new(&folder).join("AnthropicClaude").join("claude.exe"))
            .filter(|path| path.is_file())
            && std::process::Command::new(claude).spawn().is_ok()
        {
            return;
        }
        use tauri_plugin_opener::OpenerExt;
        if self.app.opener().open_url("https://claude.ai/", None::<&str>).is_err() {
            self.error("无法打开 Claude", "请在浏览器里打开 https://claude.ai/");
        }
    }

    /// The CLI's own update in a terminal, with its log, as 5.x ran it: a Terminal tab on macOS, a terminal window on
    /// Linux, a console window on Windows (the updater's own output there, without the log).
    fn update_cli(&self, binary: &str, key: &str, run: &[String]) {
        // Windows' console shows the updater's own output, without the log that notes the versions.
        #[cfg(windows)]
        let _ = binary;
        #[cfg(windows)]
        if let Err(failure) = terminal_jobs::launch_windows(run, key, &self.state) {
            self.error("无法打开命令提示符", &failure.0);
        }
        #[cfg(not(windows))]
        {
            let zone = jiff::tz::TimeZone::system();
            match terminal_jobs::update_command(binary, key, run, &self.state, None, &zone) {
                Ok(command) => {
                    #[cfg(target_os = "macos")]
                    let launched = terminal_jobs::launch(&command, "", &self.state);
                    #[cfg(not(target_os = "macos"))]
                    let launched = terminal_jobs::launch_linux(&command, &self.state);
                    if let Err(failure) = launched {
                        self.error("无法打开终端", &failure.0);
                    }
                }
                Err(failure) => self.error("无法开始更新", &failure.0),
            }
        }
    }

    /// 应用内升级: downloaded and checked in the background (the row says 正在更新 meanwhile), then the helper takes
    /// over and the app quits, to be opened again new; a failure stays on the row, with a notice, and the app goes on.
    /// Its panel closed (and not pinned) for three minutes, no phone looking: an update's restart takes nothing from
    /// anyone, and isn't there the moment they reach for the star.
    fn quiet(&self) -> bool {
        quiet(&self.app)
    }

    fn update_app(&self, version: &str) -> bool {
        self.start_update(version, false)
    }

    fn update_app_when_quiet(&self, version: &str) -> bool {
        self.start_update(version, true)
    }

    fn submit_test(&self, provider: &str, id: &str) {
        if let Some(engine) = self.engine.upgrade() {
            engine.queue(|jobs| jobs.tests.push((provider.to_owned(), id.to_owned())));
        }
    }

    fn request_refresh(&self, mode: Option<&str>) {
        if let Some(engine) = self.engine.upgrade() {
            match mode {
                Some("--refresh-range") => engine.queue(|jobs| jobs.range = true),
                Some("--prefetch-ranges") => engine.queue(|jobs| jobs.prefetch = true),
                _ => engine.queue(|jobs| jobs.refresh = true),
            }
        }
    }

    /// The range on screen, which the core's selected_range() reads back for a desktop host.
    fn save_range(&self, key: &str) {
        let _ = files::make_directory(Path::new(&self.state), 0o700);
        let mut record = Object::new();
        record.insert("range", key);
        let _ = files::replace_atomically(
            Path::new(&format!("{}/view-range.json", self.state)),
            Json::Object(record).serialized().as_bytes(),
            ".range-",
            || Ok(()),
        );
    }

    fn local_proxy(&self, base: &str) -> bool {
        host::local_address(base)
    }
}

/// Nobody is using the app: its panel closed (and not pinned) for three minutes, no phone looking, no public link
/// (Cloudflare's) open for one: the restart would bring the link back at a new address, the phone's page on the old one
/// reading nothing however long its screen had been off (R15-30). The link's hour bounds that wait.
fn quiet(app: &AppHandle) -> bool {
    !PANEL_OPEN.load(Ordering::SeqCst)
        && !PANEL_PINNED.load(Ordering::SeqCst)
        && !phone_active()
        && settled(PANEL_CHANGED.load(Ordering::SeqCst), since_start())
        && !crate::phone::public_link_open(app)
}

impl AppHost {
    /// 应用内升级 on a worker, the app quitting once the helper has it. An automatic one (`auto`) looks again once
    /// the download is checked, minutes after it started maybe: someone back at the app by then (R15-01), and it is
    /// put off, the app left open under them.
    fn start_update(&self, version: &str, auto: bool) -> bool {
        let Some(engine) = self.engine.upgrade() else { return false };
        let (app, version) = (self.app.clone(), version.to_string());
        std::thread::Builder::new()
            .name("starmeter-app-update".into())
            .spawn(move || {
                crate::data::changed(&app);
                let runtime = engine.runtime();
                let ready = || !auto || quiet(&app);
                match runtime.update_app_in_place(&version, std::process::id(), &ready) {
                    Ok(true) => app.exit(0),
                    // Another update already under way says how it goes itself; one put off is tried again later.
                    Ok(false) => crate::data::changed(&app),
                    Err(reason) => {
                        runtime.host.notify(
                            &runtime.in_panel_language(
                                &format!("更新失败：{reason}"),
                                &format!(
                                    "Couldn't update to {version}; the reason is on the Starmeter row in Tool updates"
                                ),
                            ),
                            &runtime.in_panel_language("Starmeter 更新", "Starmeter update"),
                        );
                        crate::data::changed(&app);
                    }
                }
            })
            .is_ok()
    }
}

/// The background clock: every minute what is due is read while watched (panel open or active web viewer), relaxed to
/// a 110s check (10s wakeup tick) while idle and closed so 3-minute AC sources refresh every ~3m40s (40s fetch slack)
/// and 5-minute AC / all battery sources refresh every ~5m30s (30s fetch slack, catching up in 110s if a slow network
/// fetch ever exceeds 30s). Core's `refresh_ttl` alone decides AC vs battery TTL with no extra clock-side battery cache.
/// Switches back to 2s ticks automatically during post-wake network wait and follow-up.
pub fn start_clock(engine: Arc<Engine>) {
    std::thread::Builder::new()
        .name("starmeter-clock".into())
        .spawn(move || {
            LazyLock::force(&STARTED);
            let mut clock = Clock::new(now());
            let (lock, wake) = clock_wake();
            let mut seen = *lock.lock().expect("the clock lock");
            loop {
                let active = watched();
                let step = if active || clock.recovering() { TICK } else { IDLE_TICK };
                {
                    let guard = lock.lock().expect("the clock lock");
                    if *guard == seen {
                        let (guard, _) =
                            wake.wait_timeout(guard, Duration::from_secs_f64(step)).expect("the clock lock");
                        seen = *guard;
                    } else {
                        seen = *guard;
                    }
                }
                let moment = now();
                let active = watched();
                let period = if active { ACTIVE_REFRESH } else { IDLE_REFRESH };
                match clock.tick_with(moment, step, period, online) {
                    Tick::Refresh => engine.refresh(),
                    Tick::AfterWake => {
                        // Back from sleep: the lid just opened, most likely, by someone about to use the computer.
                        note_presence();
                        engine.refresh_after_wake();
                    }
                    Tick::Wait => {}
                }
            }
        })
        .expect("the clock thread");
}

/// The clock looks at the time this often while watched (panel open or active web viewer) or recovering from sleep.
const TICK: f64 = 2.0;
/// Relaxed wakeup interval while panel is closed and no web viewer is active.
const IDLE_TICK: f64 = 10.0;
const ACTIVE_REFRESH: f64 = 60.0;
/// Closed-panel check period: 2×110s = 220s (~3m40s, 40s slack) for 180s AC sources and 3×110s = 330s (~5m30s, 30s
/// slack) for 300s AC and battery sources. No-op ticks when nothing is due exit in <1ms without notifying the UI.
const IDLE_REFRESH: f64 = 110.0;
/// The wall clock moving this much further than a 2s tick: the machine slept. The clock's own sleep doesn't count the
/// time asleep, the wall clock does.
const SLEPT: f64 = 30.0;
/// Back from sleep, the longest wait for the network before reading anyway.
const NETWORK_WAIT: f64 = 30.0;
/// After the read on waking, a second one this much later for anything the first found still joining the network.
const FOLLOW_UP: f64 = 20.0;

#[derive(Debug, PartialEq)]
enum Tick {
    Wait,
    Refresh,
    AfterWake,
}

/// When the clock reads: every minute while watched (110s checks when closed and idle so 3m/5m sources hit at ~3m40s
/// and ~5m30s); and on waking from sleep (the lid opened, or a maintenance wake), as soon as the network is back, so
/// the panel shows current figures, not the failures of the minute the Wi-Fi was away.
struct Clock {
    last: f64,
    last_refresh: f64,
    woke: Option<f64>,
    follow_up: Option<f64>,
}

impl Clock {
    fn new(moment: f64) -> Self {
        Clock { last: moment, last_refresh: moment, woke: None, follow_up: None }
    }

    fn recovering(&self) -> bool {
        self.woke.is_some() || self.follow_up.is_some()
    }

    #[cfg(test)]
    fn tick(&mut self, moment: f64, online: impl FnOnce() -> bool) -> Tick {
        self.tick_with(moment, TICK, ACTIVE_REFRESH, online)
    }

    fn tick_with(&mut self, moment: f64, step: f64, period: f64, online: impl FnOnce() -> bool) -> Tick {
        // Keep sleep detection near 30s wall-gap even at IDLE_TICK=10s (TICK+SLEPT=32s, well above normal 10s waits).
        let sleep_gap = (TICK + SLEPT).max(step + 20.0);
        if moment - self.last > sleep_gap {
            self.woke = Some(moment);
            self.follow_up = None;
        } else if moment < self.last {
            // The clock was set back: everything waited for moves back with it and keeps what was left of its wait
            // (WAKE-1: the wait for the network after waking kept the old time, and an hour back meant an hour's wait).
            let back = self.last - moment;
            self.last_refresh -= back;
            self.woke = self.woke.map(|at| at - back);
            self.follow_up = self.follow_up.map(|at| at - back);
        }
        self.last = moment;
        if let Some(woke) = self.woke {
            if moment - woke < NETWORK_WAIT && !online() {
                return Tick::Wait;
            }
            self.woke = None;
            self.follow_up = Some(moment + FOLLOW_UP);
            self.last_refresh = moment;
            return Tick::AfterWake;
        }
        if self.follow_up.is_some_and(|at| moment >= at) {
            self.follow_up = None;
            self.last_refresh = moment;
            return Tick::AfterWake;
        }
        if moment - self.last_refresh >= period {
            self.last_refresh = moment;
            return Tick::Refresh;
        }
        Tick::Wait
    }
}

fn online() -> bool {
    #[cfg(target_os = "macos")]
    return macos::online();
    #[cfg(not(target_os = "macos"))]
    true
}

/// Today's dashboard from today's range cache as it stands (its figures and other computers'), if it was written again
/// since `seen`: nothing read from the logs, nothing fetched when there is no cache.
fn today_from_cache(runtime: &Runtime, seen: &mut f64) -> Option<Value> {
    let record = runtime.read_cache(&runtime.range_cache_name(Some("today")));
    let stamp = record.get("fetchedAt").and_then(Json::python_float)?;
    if stamp == *seen {
        return None;
    }
    let bundle = record.get("payload").and_then(Json::as_object).cloned()?;
    let merged = runtime.with_devices("today", starmeter_core::object! { "payload" => bundle });
    let loaded = (merged.get("payload").and_then(Json::as_object).cloned(), None);
    let value = runtime.render(|| runtime.range_dashboard("today", Some("tool"), loaded, now()));
    *seen = stamp;
    Some(to_value(Json::Object(value)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R15-02: three minutes from the last sign of someone, the app's start counting as one, on the app's own clock.
    #[test]
    fn an_update_waits_three_minutes_from_the_start_or_the_last_sign_of_someone() {
        // Just started (nothing opened yet): not before three minutes are up.
        assert!(!settled(0, 10));
        assert!(!settled(0, QUIET_AFTER - 1));
        assert!(settled(0, QUIET_AFTER));
        // The panel closed, or the computer woke, at 600 s.
        assert!(!settled(600, 700));
        assert!(settled(600, 600 + QUIET_AFTER));
        // A mark ahead of the clock (it can't be, on a clock that never goes back) holds back, never lets through.
        assert!(!settled(900, 600));
        // The mark is on the app's clock: noted now, it is not three minutes ago.
        note_presence();
        assert!(!settled(PANEL_CHANGED.load(Ordering::SeqCst), since_start()));
    }

    /// STAGE-14: the live readings' today comes from the cache only. No cache: nothing, and nothing fetched (the logs
    /// not read: no cache written). A cache: its dashboard; the same cache again: nothing to render; written again:
    /// rendered again.
    #[test]
    fn the_readings_today_comes_from_the_cache_alone() {
        let home = std::env::temp_dir().join(format!("starmeter-today-{}", starmeter_core::runtime::random_hex(6)));
        let (state, cache) = (home.join("state"), home.join("cache"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(state.join("preferences.json"), r#"{"schema":1,"visible":["summary","claude"]}"#).unwrap();
        let environment: HashMap<String, String> = [
            ("HOME", home.to_string_lossy().into_owned()),
            ("OCX_STATE_DIR", state.to_string_lossy().into_owned()),
            ("OCX_CACHE_DIR", cache.to_string_lossy().into_owned()),
            ("PATH", home.join("bin").to_string_lossy().into_owned()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
        let runtime = Runtime::new(environment, "starmeter");
        let path = runtime.cache_path(&runtime.range_cache_name(Some("today")));
        let mut seen = 0.0;
        assert!(today_from_cache(&runtime, &mut seen).is_none());
        assert!(!Path::new(&path).exists(), "fetched: {path}");
        let write = |at: f64| {
            let record = serde_json::json!({"schema": 1, "fetchedAt": at, "day": starmeter_core::runtime::today(),
                "payload": {"range": "today", "start": at - 3600.0, "end": at}});
            std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, record.to_string()).unwrap();
        };
        write(now() - 5.0);
        let dashboard = today_from_cache(&runtime, &mut seen).expect("today's dashboard");
        assert_eq!(dashboard["rangeKey"], "today", "{dashboard}");
        assert!(today_from_cache(&runtime, &mut seen).is_none(), "the same cache rendered again");
        write(now());
        assert!(today_from_cache(&runtime, &mut seen).is_some());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// STAGE-1: a session last read running, still in 会话's cache, goes to a phone's live view only while 会话 is on
    /// the homepage; turned off, nothing of it does (no row, no turn's start).
    #[test]
    fn the_live_view_has_no_sessions_while_they_are_off_the_homepage() {
        let home = std::env::temp_dir().join(format!("starmeter-live-{}", starmeter_core::runtime::random_hex(6)));
        let (state, cache) = (home.join("state"), home.join("cache"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        let moment = now();
        let record = serde_json::json!({
            "schema": 1, "fetchedAt": moment,
            "payload": {"sessions": [{
                "id": "s1", "title": "重做设置页", "tool": "claude", "state": "running", "at": moment,
                "turns": [{"at": moment - 30.0, "requests": 1}],
            }]},
        });
        let environment: HashMap<String, String> = [
            ("HOME", home.to_string_lossy().into_owned()),
            ("OCX_STATE_DIR", state.to_string_lossy().into_owned()),
            ("OCX_CACHE_DIR", cache.to_string_lossy().into_owned()),
            ("PATH", home.join("bin").to_string_lossy().into_owned()),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
        let read = |visible: &str| {
            std::fs::write(state.join("preferences.json"), format!(r#"{{"schema":1,"visible":[{visible}]}}"#)).unwrap();
            let runtime = Runtime::new(environment.clone(), "starmeter");
            let path = runtime.cache_path("sessions");
            std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, record.to_string()).unwrap();
            live_sessions(&runtime)
        };
        let (entry, turns, _) = read(r#""claude","sessions""#);
        assert_eq!(entry["label"], "会话", "{entry}");
        assert_eq!(turns.get("s1").and_then(Value::as_f64), Some(moment - 30.0));
        let (entry, turns, _) = read(r#""claude""#);
        assert!(entry.is_null(), "{entry}");
        assert!(turns.is_empty(), "{turns:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Two-second looks from `from` to `to`, each answered by `online`; the moments the clock read, and how.
    fn run(clock: &mut Clock, from: f64, to: f64, online: impl Fn(f64) -> bool) -> Vec<(f64, Tick)> {
        let mut out = Vec::new();
        let mut moment = from;
        while moment <= to {
            let tick = clock.tick(moment, || online(moment));
            if tick != Tick::Wait {
                out.push((moment, tick));
            }
            moment += TICK;
        }
        out
    }

    #[test]
    fn awake_it_refreshes_every_minute() {
        let mut clock = Clock::new(0.0);
        let ticks = run(&mut clock, 2.0, 180.0, |_| true);
        assert_eq!(ticks, vec![(60.0, Tick::Refresh), (120.0, Tick::Refresh), (180.0, Tick::Refresh)]);
    }

    #[test]
    fn waking_it_reads_once_the_network_is_back_and_again_twenty_seconds_later() {
        let mut clock = Clock::new(0.0);
        assert_eq!(run(&mut clock, 2.0, 50.0, |_| true), vec![]);
        // Asleep for an hour; the Wi-Fi joins six seconds after the lid opens.
        let woke = 3650.0;
        let ticks = run(&mut clock, woke, woke + 90.0, |moment| moment >= woke + 6.0);
        assert_eq!(
            ticks,
            vec![(woke + 6.0, Tick::AfterWake), (woke + 26.0, Tick::AfterWake), (woke + 86.0, Tick::Refresh)]
        );
    }

    #[test]
    fn with_no_network_it_reads_anyway_after_half_a_minute() {
        let mut clock = Clock::new(0.0);
        let woke = 7200.0;
        let ticks = run(&mut clock, woke, woke + 52.0, |_| false);
        assert_eq!(ticks, vec![(woke + 30.0, Tick::AfterWake), (woke + 50.0, Tick::AfterWake)]);
    }

    #[test]
    fn the_network_question_links_and_answers() {
        // On a machine with a network this says so; the answer is printed for a look by hand.
        println!("online: {}", online());
    }

    #[test]
    fn a_clock_set_back_while_waiting_for_the_network_still_waits_half_a_minute_at_most() {
        for back in [180.0, 600.0, 3600.0] {
            let mut clock = Clock::new(0.0);
            let woke = 7200.0;
            assert_eq!(clock.tick(woke, || false), Tick::Wait);
            assert_eq!(clock.tick(woke + 10.0, || false), Tick::Wait);
            // Ten seconds into the wait, the clock goes back; offline, the read comes about twenty seconds later all
            // the same (the look that saw the jump counts for nothing: one look, two seconds, at most).
            let now = woke + 12.0 - back;
            let ticks = run(&mut clock, now, now + 42.0, |_| false);
            assert_eq!(ticks, vec![(now + 20.0, Tick::AfterWake), (now + 40.0, Tick::AfterWake)], "{back}s back");
        }
    }

    #[test]
    fn a_clock_set_back_keeps_the_minute() {
        let mut clock = Clock::new(1000.0);
        assert_eq!(clock.tick(500.0, || true), Tick::Wait);
        assert_eq!(run(&mut clock, 502.0, 562.0, |_| true), vec![(560.0, Tick::Refresh)]);
    }

    #[test]
    fn idle_panel_hits_three_and_five_minute_sources_with_slack_and_quick_slow_network_catchup() {
        // Unified 110s idle check:
        // - 180s AC sources refresh every 220s (~3m40s) even with a 35s fetch;
        // - 300s AC and battery sources refresh every 330s (~5m30s) even with a 25s fetch (never slower on AC than battery);
        // - a slow-network source taking >30s (e.g. 35s) catches up 110s later at 440s (~7m20s) instead of doubling to 10m40s.
        let simulate = |core_ttl: f64, fetch_secs: f64, limit: f64| -> Vec<f64> {
            let mut clock = Clock::new(0.0);
            let mut fetched_at = 0.0_f64;
            let mut refreshed = Vec::new();
            let mut moment = IDLE_TICK;
            while moment <= limit {
                if clock.tick_with(moment, IDLE_TICK, IDLE_REFRESH, || true) == Tick::Refresh
                    && moment - fetched_at >= core_ttl
                {
                    fetched_at = moment + fetch_secs;
                    refreshed.push(moment);
                }
                moment += IDLE_TICK;
            }
            refreshed
        };
        assert_eq!(simulate(180.0, 35.0, 700.0), vec![220.0, 440.0, 660.0], "180s AC source with 35s fetch");
        assert_eq!(simulate(300.0, 25.0, 700.0), vec![330.0, 660.0], "300s AC/battery source with 25s fetch");
        assert_eq!(
            simulate(300.0, 35.0, 800.0),
            vec![330.0, 770.0],
            "300s source >30s fetch catches up in +110s, not +320s"
        );
    }

    #[test]
    fn idle_clock_detects_thirty_five_second_sleep_and_recovers_at_two_second_precision() {
        let mut clock = Clock::new(0.0);
        // Normal idle 10s ticks must not false-trigger sleep.
        assert_eq!(clock.tick_with(10.0, IDLE_TICK, IDLE_REFRESH, || true), Tick::Wait);
        assert!(!clock.recovering());
        // 35s wall jump (> 32s threshold, previously missed by 15+30=45s) triggers sleep recovery immediately.
        let woke = 45.0;
        assert_eq!(clock.tick_with(woke, IDLE_TICK, IDLE_REFRESH, || false), Tick::Wait);
        assert!(clock.recovering(), "must enter 2s recovery cadence while waiting for network");
        // Recovery runs at TICK=2s so NETWORK_WAIT=30s and FOLLOW_UP=20s stay exact.
        let ticks = run(&mut clock, woke + 2.0, woke + 52.0, |_| false);
        assert_eq!(ticks, vec![(woke + 30.0, Tick::AfterWake), (woke + 50.0, Tick::AfterWake)]);
        assert!(!clock.recovering(), "returns to idle cadence after follow-up completes");
    }

    #[test]
    fn wake_clock_generation_prevents_lost_wakeups() {
        let (lock, _) = clock_wake();
        let before = *lock.lock().expect("the clock lock");
        wake_clock();
        let after = *lock.lock().expect("the clock lock");
        assert_eq!(after, before.wrapping_add(1));
    }
}
