//! SwiftBar's panel: the plugin's engine renders the snapshot and runs the actions with the plugin's own permissions;
//! the panel only reads and asks, through files, as 5.x's panel did (running the engine here would meet macOS's
//! Documents/TCC prompts).
//!
//! - The snapshot is the file passed as `--snapshot` (the plugin's cache/panel-view.json); its folder is watched.
//! - An action is written beside it as panel-action.json `{"id", "action", "createdAt"}`, then SwiftBar is asked to
//!   run the plugin (swiftbar://refreshplugin?name=<plugin>) without coming forward. The engine runs it only if the
//!   snapshot offered it, and leaves panel-action-receipt.json `{"id", "status", "preferences", …}`.
//! - The panel says whether it is open in panel-state.json, so the engine relaxes its pace while it is closed; the
//!   plugin's panel-open.json says whether a click asked for the homepage or the module list.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use tauri::AppHandle;

type HistoryEnv = (Option<PathBuf>, Option<String>);

#[derive(Default)]
struct LiveWakeState {
    /// Last non-blocking live-wake timestamp in Unix ms (deduplicates concurrent web/phone viewers).
    last_wake_ms: u64,
    /// Snapshot mtime (Unix ms) observed when we issued `last_wake_ms`.
    wake_base_mtime_ms: Option<u64>,
    /// Snapshot mtime (Unix ms) of our own wake's writeback, once observed, so slow writebacks (0.4-1.0s at 1s or
    /// 1.3-2.0s at 2s) are never mistaken for a fresh external write (`LIVE-POLL-2`).
    own_writeback_mtime_ms: Option<u64>,
}

pub struct Files {
    snapshot: PathBuf,
    folder: PathBuf,
    /// Custom state directory passed by the plugin via `--state-dir` (honoring `OCX_STATE_DIR` even under `open -a`).
    state_dir: Option<PathBuf>,
    /// SwiftBar's name for the plugin: its file name up to the first dot (2.1.x matches nothing else).
    name: String,
    seen: Mutex<Option<SystemTime>>,
    /// The last question the plugin asked through `panel-ask.json`, so it reaches the panel once.
    asked: Mutex<Option<String>>,
    /// What panel-state.json says: whether the panel is on screen, and until when a phone is looking.
    state: Mutex<(bool, f64)>,
    /// One action at a time, as the engine claims one request file.
    turn: tokio_mutex::Mutex,
    /// Tracks our own live-wake cadence and writeback separately from external snapshot writes.
    live_wake: Mutex<LiveWakeState>,
    /// Cached `(config.local.sh mtime, (codex_home, timezone))` sourced via bash so repeated history queries avoid
    /// re-spawning `/bin/bash` while still picking up edits (`HIST-10`).
    history_env: Mutex<Option<(Option<SystemTime>, HistoryEnv)>>,
    /// Generation counter + Condvar: wakes the snapshot watcher immediately without losing wakeups.
    watch_wake: (Mutex<u64>, Condvar),
    /// How long a claimed action is waited on: as long as a question the plugin asks (it may be waiting on the user),
    /// and no longer, for a plugin that quit before writing its receipt would otherwise hold every later action.
    claimed_limit: Duration,
}

/// As long as the panel waits for an answer to a question (`ask.rs`).
const CLAIMED_LIMIT: Duration = Duration::from_secs(900);

/// A tiny async mutex (the app has no tokio dependency of its own): actions queue in order.
mod tokio_mutex {
    use std::sync::{Arc, Condvar, Mutex as StdMutex};

    #[derive(Default, Clone)]
    pub struct Mutex(Arc<(StdMutex<bool>, Condvar)>);

    pub struct Guard(Arc<(StdMutex<bool>, Condvar)>);

    impl Mutex {
        /// Non-blocking try_lock: returns None if an action is currently running.
        pub fn try_lock(&self) -> Option<Guard> {
            let (busy, _) = &*self.0;
            let mut taken = busy.lock().expect("the action turn");
            if *taken {
                return None;
            }
            *taken = true;
            Some(Guard(self.0.clone()))
        }

        /// Blocking; called from a blocking task.
        pub fn lock(&self) -> Guard {
            let (busy, wake) = &*self.0;
            let mut taken = busy.lock().expect("the action turn");
            while *taken {
                taken = wake.wait(taken).expect("the action turn");
            }
            *taken = true;
            Guard(self.0.clone())
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let (busy, wake) = &*self.0;
            *busy.lock().expect("the action turn") = false;
            wake.notify_one();
        }
    }
}

fn argument(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// Written whole, private to the user (the folder is the plugin's private cache).
fn write_private(path: &Path, value: &Value) -> bool {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    if std::fs::write(&temporary, value.to_string()).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temporary, path).is_ok()
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn now() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

impl Files {
    /// From the plugin's launch arguments: `--plugin <entry> --snapshot <cache>/panel-view.json`.
    pub fn from_args(args: &[String]) -> Option<Self> {
        let snapshot = PathBuf::from(argument(args, "--snapshot")?);
        let plugin = argument(args, "--plugin").unwrap_or_default();
        let name = Path::new(&plugin)
            .file_name()
            .map(|file| file.to_string_lossy().split('.').next().unwrap_or("starmeter").to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "starmeter".into());
        let folder = snapshot.parent().map(Path::to_path_buf).unwrap_or_default();
        let state_dir =
            argument(args, "--state-dir").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(PathBuf::from);
        Some(Files {
            snapshot,
            folder,
            state_dir,
            name,
            seen: Mutex::new(None),
            asked: Mutex::new(None),
            state: Mutex::new((false, 0.0)),
            turn: tokio_mutex::Mutex::default(),
            live_wake: Mutex::new(LiveWakeState::default()),
            history_env: Mutex::new(None),
            watch_wake: (Mutex::new(0), Condvar::new()),
            claimed_limit: CLAIMED_LIMIT,
        })
    }

    /// No plugin arguments: an empty panel, nothing read or sent.
    pub fn empty() -> Self {
        Files {
            snapshot: PathBuf::new(),
            folder: PathBuf::new(),
            state_dir: None,
            name: "starmeter".into(),
            seen: Mutex::new(None),
            asked: Mutex::new(None),
            state: Mutex::new((false, 0.0)),
            turn: tokio_mutex::Mutex::default(),
            live_wake: Mutex::new(LiveWakeState::default()),
            history_env: Mutex::new(None),
            watch_wake: (Mutex::new(0), Condvar::new()),
            claimed_limit: CLAIMED_LIMIT,
        }
    }

    /// The state directory for this SwiftBar plugin (`--state-dir` when provided, else default `desktop::state_dir`).
    pub fn state_dir(&self) -> PathBuf {
        if let Some(custom) = &self.state_dir {
            return custom.clone();
        }
        let env: std::collections::HashMap<String, String> = std::env::vars().collect();
        PathBuf::from(starmeter_core::desktop::state_dir(starmeter_core::desktop::Shell::current(), &env))
    }

    /// Reads optional `OCX_TIMEZONE` and `CODEX_HOME` overrides from `<state_dir>/config.local.sh` via the same bash
    /// sourcing helper used by the standalone macOS app (properly handling inline comments and `$HOME` expansion),
    /// cached by `config.local.sh` mtime so repeated history polls incur only a single `stat` (`HIST-10`).
    pub fn history_context(&self) -> (Option<PathBuf>, Option<String>) {
        let config_path = self.state_dir().join("config.local.sh");
        let mtime = modified(&config_path);
        if let Ok(guard) = self.history_env.lock()
            && let Some((cached_mtime, ref cached)) = *guard
            && cached_mtime == mtime
        {
            return cached.clone();
        }
        let mut env: std::collections::HashMap<String, String> = std::env::vars().collect();
        if config_path.is_file()
            && let Some(loaded) = starmeter_core::desktop::sourced(&config_path.to_string_lossy(), &env)
        {
            env = loaded;
        }
        let non_empty = |key: &str| env.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()).map(str::to_string);
        let codex_home = non_empty("CODEX_HOME")
            .map(|raw| starmeter_core::files::paths::expand_user(&raw))
            .or_else(|| non_empty("HOME").map(|h| PathBuf::from(h).join(".codex")));
        let tz = non_empty("OCX_TIMEZONE").or_else(|| non_empty("TZ"));
        let result = (codex_home, tz);
        if let Ok(mut guard) = self.history_env.lock() {
            *guard = Some((mtime, result.clone()));
        }
        result
    }

    /// Modification timestamp of the snapshot file (single `stat`, zero file read/JSON parse).
    pub fn snapshot_modified(&self) -> Option<SystemTime> {
        modified(&self.snapshot)
    }

    /// Wakes the snapshot watcher thread immediately (on panel open, pin, or action).
    pub fn wake_watcher(&self) {
        let mut generation = self.watch_wake.0.lock().expect("the watcher wake lock");
        *generation = generation.wrapping_add(1);
        self.watch_wake.1.notify_all();
    }

    fn note_snapshot_mtime_ms(&self, mtime_ms: u64) {
        let mut live = self.live_wake.lock().expect("the live wake lock");
        if live.last_wake_ms > 0
            && live.own_writeback_mtime_ms.is_none()
            && Some(mtime_ms) != live.wake_base_mtime_ms
            && mtime_ms.saturating_add(50) >= live.last_wake_ms
        {
            live.own_writeback_mtime_ms = Some(mtime_ms);
        }
    }

    /// The snapshot as it is, not taken as seen (the panel is still told of a new one): what a phone's last minutes keep.
    pub fn peek(&self) -> Value {
        read(&self.snapshot).unwrap_or(Value::Null)
    }

    /// Read-only snapshot for phone/live consumers that must NOT advance the desktop watcher's `seen` timestamp
    /// (LIVE-SNAPSHOT-1: otherwise a phone read silences the desktop panel's `snapshot-changed` notification).
    pub fn snapshot_readonly(&self) -> Value {
        read(&self.snapshot).unwrap_or_else(|| json!({"schema": 1, "entries": []}))
    }

    pub fn snapshot(&self) -> Value {
        *self.seen.lock().expect("the seen lock") = modified(&self.snapshot);
        self.snapshot_readonly()
    }

    /// When each session's latest turn began (in Unix seconds) and which running sessions are awaiting their first
    /// request (`pending`, LIVE-TURN-1), read from the plugin's own `sessions.json` cache beside `panel-view.json`.
    pub fn turns_and_pending(&self) -> (serde_json::Map<String, Value>, Vec<String>) {
        let mut turns = serde_json::Map::new();
        let mut pending = Vec::new();
        let Some(sessions) = read(&self.folder.join("sessions.json"))
            .and_then(|record| record.get("payload")?.get("sessions")?.as_array().cloned())
        else {
            return (turns, pending);
        };
        for session in sessions {
            let id = session.get("id").and_then(Value::as_str);
            let first = session.get("turns").and_then(Value::as_array).and_then(|turns| turns.first());
            let began = first.and_then(|turn| turn.get("at")).and_then(Value::as_f64);
            if let (Some(id), Some(began)) = (id, began) {
                turns.insert(id.to_string(), json!(began));
            }
            if let Some(id) = id
                && session.get("state").and_then(Value::as_str) == Some("running")
                && first.is_some_and(|turn| turn.get("requests").and_then(Value::as_f64).unwrap_or(0.0) == 0.0)
            {
                pending.push(id.to_string());
            }
        }
        (turns, pending)
    }

    /// The homepage or the module list, when the plugin's click asked within the last 30 seconds.
    pub fn requested_modules(&self) -> Option<bool> {
        let path = self.folder.join("panel-open.json");
        let record = read(&path)?;
        let created = record.get("createdAt").and_then(Value::as_f64)?;
        let _ = std::fs::remove_file(&path);
        (now() - created < 30.0).then(|| record.get("mode").and_then(Value::as_str) == Some("modules"))
    }

    pub fn publish_visibility(&self, visible: bool) {
        let mut state = self.state.lock().expect("the state lock");
        state.0 = visible;
        self.publish_state(*state);
        if visible {
            self.wake_watcher();
        }
    }

    /// A phone is looking at the homepage (在手机上看) until then: the plugin keeps the open panel's pace meanwhile,
    /// without sending its questions here.
    pub fn phone_looking(&self, until: f64) {
        let mut state = self.state.lock().expect("the state lock");
        state.1 = until;
        self.publish_state(*state);
        self.wake_watcher();
    }

    /// At the panel's start, before it is shown or a phone reads it: this process in panel-state.json, closed. One
    /// started hidden (an update bringing 在手机上看 back, `--background`) wrote nothing until then, so the file still
    /// named the panel the update had quit; the plugin's next update took the panel for gone, never looked at its
    /// Cloudflare link, and quit it with the link open, a phone with its screen off left on the old address (R17-03).
    pub fn announce(&self) {
        let state = *self.state.lock().expect("the state lock");
        self.publish_state(state);
    }

    fn publish_state(&self, (visible, phone_until): (bool, f64)) {
        if self.folder.as_os_str().is_empty() {
            return;
        }
        write_private(
            &self.folder.join("panel-state.json"),
            // "asks": the plugin's questions come to this panel (panel-ask.json) instead of AppleScript dialogs.
            &json!({"schema": 1, "visible": visible, "asks": true, "pid": std::process::id(), "phoneUntil": phone_until}),
        );
    }

    /// Watches the snapshot (written whole by the engine, so its folder's files are replaced): fast while pinned
    /// (150ms), responsive while open (300ms), and relaxed while closed (10s, waking immediately via Condvar on open
    /// or action) so a hidden panel wakes the CPU almost never.
    pub fn watch(self: &std::sync::Arc<Self>, app: AppHandle) {
        let files = self.clone();
        std::thread::Builder::new()
            .name("starmeter-snapshot".into())
            .spawn(move || {
                let mut wake_seen = *files.watch_wake.0.lock().expect("the watcher wake lock");
                loop {
                    let open = crate::engine::PANEL_OPEN.load(Ordering::SeqCst);
                    let pinned = crate::engine::PANEL_PINNED.load(Ordering::SeqCst);
                    let wait = if open && pinned {
                        Duration::from_millis(150)
                    } else if open {
                        Duration::from_millis(300)
                    } else {
                        Duration::from_secs(10)
                    };
                    {
                        let guard = files.watch_wake.0.lock().expect("the watcher wake lock");
                        if *guard == wake_seen {
                            let (guard, _) =
                                files.watch_wake.1.wait_timeout(guard, wait).expect("the watcher wake lock");
                            wake_seen = *guard;
                        } else {
                            wake_seen = *guard;
                        }
                    }
                    let open = crate::engine::PANEL_OPEN.load(Ordering::SeqCst);
                    let current = modified(&files.snapshot);
                    if let Some(mtime_ms) = current
                        .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                    {
                        files.note_snapshot_mtime_ms(mtime_ms);
                    }
                    let changed = {
                        let mut seen = files.seen.lock().expect("the seen lock");
                        let changed = current.is_some() && current != *seen;
                        *seen = current;
                        changed
                    };
                    if changed {
                        crate::data::changed(&app);
                    }
                    if open {
                        files.pass_question(&app);
                    }
                }
            })
            .expect("the snapshot watcher");
    }

    /// A question the plugin is waiting on (it runs the action): shown once, under the row that asked.
    /// Native folder/file pickers (`kind == "path"`) run directly in the Tauri panel above the open window so the
    /// panel never disappears when choosing a folder.
    fn pass_question(&self, app: &AppHandle) {
        let Some(question) = read(&self.folder.join("panel-ask.json")) else { return };
        let Some(id) = question.get("id").and_then(Value::as_str).map(String::from) else { return };
        let mut asked = self.asked.lock().expect("the asked lock");
        if asked.as_deref() == Some(id.as_str()) {
            return;
        }
        *asked = Some(id.clone());
        drop(asked);
        if question.get("kind").and_then(Value::as_str) == Some("path") {
            let folder = question.get("folder").and_then(Value::as_bool).unwrap_or(false);
            let title = question.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            let app = app.clone();
            let files_folder = self.folder.clone();
            let _ = std::thread::Builder::new().name("swiftbar-path-picker".into()).spawn(move || {
                use tauri_plugin_dialog::DialogExt;
                crate::panel::step_aside(&app, true);
                #[cfg(target_os = "macos")]
                crate::macos::on_main(&app, crate::macos::activate);
                let dialog = app.dialog().file().set_title(&title);
                let picked = if folder { dialog.blocking_pick_folder() } else { dialog.blocking_pick_file() }
                    .and_then(|p| p.into_path().ok())
                    .map(|p| p.to_string_lossy().into_owned());
                crate::panel::step_aside(&app, false);
                let answer = picked.map(Value::String).unwrap_or(Value::Null);
                write_private(&files_folder.join("panel-answer.json"), &json!({"id": id, "answer": answer}));
            });
            return;
        }
        if crate::ask::typed_into(&question) {
            crate::ask::set_swiftbar_asking(app, true);
        }
        let _ = tauri::Emitter::emit(app, "panel-ask", question);
    }

    /// The panel's answer to the plugin's question.
    pub fn answer(&self, app: &AppHandle, id: &str, answer: Value) {
        crate::ask::set_swiftbar_asking(app, false);
        write_private(&self.folder.join("panel-answer.json"), &json!({"id": id, "answer": answer}));
    }

    fn wake(&self) {
        let url = refresh_link(&self.name);
        #[cfg(all(target_os = "macos", not(test)))]
        crate::macos::open_url(&url, false);
        #[cfg(any(not(target_os = "macos"), test))]
        let _ = url;
    }

    /// Triggers a non-blocking `refresh-live` action through SwiftBar at the user's chosen `pinInterval` cadence when
    /// no other action is in flight. Tracks this instance's own wake cadence (`last_wake_ms`) separately from external
    /// snapshot writes so slow plugin writeback delays (350ms, 750ms, 1500ms) never cause a single viewer to skip every
    /// other poll (`LIVE-POLL-1`), while still deduplicating concurrent viewers and skipping wakes when an external
    /// refresh just wrote a fresh snapshot.
    pub fn request_live_if_stale(&self, interval_secs: f64) -> bool {
        let now_ms = (now() * 1000.0) as u64;
        let mtime_ms = modified(&self.snapshot)
            .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        self.request_live_if_stale_at(interval_secs, now_ms, mtime_ms)
    }

    fn request_live_if_stale_at(&self, interval_secs: f64, now_ms: u64, snapshot_mtime_ms: Option<u64>) -> bool {
        if self.folder.as_os_str().is_empty() {
            return false;
        }
        let interval = interval_secs.clamp(1.0, 5.0);
        let min_gap_ms = ((interval - 0.25).max(0.75) * 1000.0) as u64;
        let mut live = self.live_wake.lock().expect("the live wake lock");
        if live.last_wake_ms > 0 && now_ms.saturating_sub(live.last_wake_ms) < min_gap_ms {
            return false;
        }
        if let Some(mtime_ms) = snapshot_mtime_ms {
            let age_ms = now_ms.saturating_sub(mtime_ms);
            // First poll ever: skip if an external run already wrote a fresh snapshot within this interval.
            if live.last_wake_ms == 0 {
                if age_ms < min_gap_ms {
                    return false;
                }
            } else {
                // First snapshot write at/after our wake is our own writeback regardless of latency (0.4-1.0s at 1s or
                // 1.3-2.0s at 2s): record it and never skip the next scheduled poll because of it (LIVE-POLL-2).
                if live.own_writeback_mtime_ms.is_none()
                    && Some(mtime_ms) != live.wake_base_mtime_ms
                    && mtime_ms.saturating_add(50) >= live.last_wake_ms
                {
                    live.own_writeback_mtime_ms = Some(mtime_ms);
                }
                // Only skip if a *subsequent* external write landed after our own writeback and is still fresh.
                let external_fresh_ms = ((interval * 0.35).min(1.5) * 1000.0) as u64;
                if live.own_writeback_mtime_ms.is_some_and(|own| mtime_ms > own) && age_ms < external_fresh_ms {
                    return false;
                }
            }
        }
        let Some(_turn) = self.turn.try_lock() else { return false };
        let request = self.folder.join("panel-action.json");
        if request.exists() {
            return false;
        }
        let id = format!("live-{:x}-{:x}", std::process::id(), now_ms);
        if write_private(&request, &json!({"id": id, "action": ["refresh-live"], "createdAt": now_ms as f64 / 1000.0}))
        {
            live.last_wake_ms = now_ms;
            live.wake_base_mtime_ms = snapshot_mtime_ms;
            live.own_writeback_mtime_ms = None;
            drop(live);
            self.wake();
            self.wake_watcher();
            return true;
        }
        false
    }

    /// Queues an action for the plugin and waits for its receipt: automatic refreshes give up after 3 seconds; display
    /// preferences after 20 and others after 8 unless the engine has claimed them (a question may be waiting on the user).
    pub fn act(&self, action: &[String]) -> (String, Option<Value>) {
        if self.folder.as_os_str().is_empty() {
            return ("failed".into(), None);
        }
        let _turn = self.turn.lock();
        let id = format!(
            "{:x}{:x}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        );
        let request = self.folder.join("panel-action.json");
        let receipt = self.folder.join("panel-action-receipt.json");
        if !write_private(&request, &json!({"id": id, "action": action, "createdAt": now()})) {
            return ("failed".into(), None);
        }
        self.wake();
        self.wake_watcher();
        let automatic =
            matches!(action.first().map(String::as_str), Some("refresh-view" | "refresh-source" | "refresh-live"));
        let preference = matches!(
            action.first().map(String::as_str),
            Some("set-module" | "set-appearance" | "set-theme" | "reset-modules" | "set-collapse" | "set-expanded")
        );
        let limit = Duration::from_secs(if automatic {
            3
        } else if preference {
            20
        } else {
            8
        });
        let started = Instant::now();
        let mut woken_again = false;
        loop {
            std::thread::sleep(Duration::from_millis(60));
            if let Some(answer) =
                read(&receipt).filter(|answer| answer.get("id").and_then(Value::as_str) == Some(id.as_str()))
            {
                let status = answer.get("status").and_then(Value::as_str).unwrap_or("failed");
                let preferences = answer.get("preferences").filter(|p| p.is_object()).cloned();
                return (if status == "done" { "done" } else { "failed" }.into(), preferences);
            }
            let claimed = !request.exists();
            // SwiftBar can miss a wake-up; ask once more (it claims the same file at most once).
            if !woken_again && !claimed && started.elapsed() > Duration::from_millis(800) {
                woken_again = true;
                self.wake();
            }
            // Once the plugin has claimed the action it may be waiting on a question answered in this panel, so the
            // panel waits for the receipt rather than giving up under the user.
            if (started.elapsed() > limit && (automatic || !claimed)) || started.elapsed() > self.claimed_limit {
                if !claimed {
                    let _ = std::fs::remove_file(&request);
                }
                return ("failed".into(), None);
            }
        }
    }
}

/// SwiftBar's link to refresh a plugin, its name (a renamed one's spaces and Chinese too) written into the link.
fn refresh_link(name: &str) -> String {
    let name: String = name
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect();
    format!("swiftbar://refreshplugin?name={name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_plugins_name_is_written_into_the_refresh_link() {
        assert_eq!(refresh_link("starmeter"), "swiftbar://refreshplugin?name=starmeter");
        assert_eq!(refresh_link("my meter 星"), "swiftbar://refreshplugin?name=my%20meter%20%E6%98%9F");
    }

    fn folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "starmeter-swiftbar-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&folder).expect("a test folder");
        folder
    }

    #[test]
    fn reads_the_arguments_and_names_the_plugin() {
        let args: Vec<String> = ["app", "--plugin", "/x/starmeter.30s.sh", "--snapshot", "/c/panel-view.json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let files = Files::from_args(&args).expect("panel mode");
        assert_eq!(files.name, "starmeter");
        assert_eq!(files.folder, PathBuf::from("/c"));
    }

    /// R17-03: a panel started hidden names itself in panel-state.json at once, closed, in place of the panel an update
    /// quit, so the plugin's next update sees it running (and its Cloudflare link open) instead of taking it for gone.
    #[test]
    fn a_panel_started_hidden_names_itself_in_its_state_at_once() {
        let folder = folder().join("announce");
        std::fs::create_dir_all(&folder).expect("a test folder");
        let state = folder.join("panel-state.json");
        std::fs::write(&state, r#"{"schema":1,"visible":true,"asks":true,"pid":1,"phoneUntil":9999999999}"#)
            .expect("the old panel's state");
        let snapshot = folder.join("panel-view.json").to_string_lossy().into_owned();
        let args: Vec<String> = ["app", "--swiftbar-panel", "--background", "--plugin", "/x/starmeter.30s.sh"]
            .iter()
            .map(|s| s.to_string())
            .chain(["--snapshot".to_string(), snapshot])
            .collect();
        let files = Files::from_args(&args).expect("panel mode");
        files.announce();
        let written = read(&state).expect("the panel's state");
        assert_eq!(written["pid"], json!(std::process::id()));
        assert_eq!(written["visible"], json!(false));
        assert_eq!(written["phoneUntil"], json!(0.0));
        // Without the plugin's arguments there is nowhere to write it.
        Files::empty().announce();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn reads_custom_state_dir_argument() {
        let args: Vec<String> = [
            "app",
            "--plugin",
            "/x/starmeter.30s.sh",
            "--snapshot",
            "/c/panel-view.json",
            "--state-dir",
            "/custom/starmeter-state",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let files = Files::from_args(&args).expect("panel mode");
        assert_eq!(files.state_dir(), PathBuf::from("/custom/starmeter-state"));
    }

    #[test]
    fn an_action_goes_out_as_a_file_and_its_receipt_comes_back() {
        let folder = folder();
        let snapshot = folder.join("panel-view.json");
        std::fs::write(&snapshot, b"{}").expect("a snapshot");
        let args = vec![
            "app".to_string(),
            "--plugin".into(),
            "/x/starmeter.30s.sh".into(),
            "--snapshot".into(),
            snapshot.to_string_lossy().into_owned(),
        ];
        let files = Files::from_args(&args).expect("panel mode");
        // The plugin's engine: claims the request and answers it.
        let engine = folder.clone();
        let worker = std::thread::spawn(move || {
            let request = engine.join("panel-action.json");
            for _ in 0..200 {
                if let Some(record) = read(&request) {
                    let _ = std::fs::remove_file(&request);
                    assert_eq!(record["action"], json!(["set-theme", "dark"]));
                    let receipt = json!({"schema": 1, "id": record["id"], "status": "done", "preferences": {"revision": 7, "theme": "dark"}});
                    std::fs::write(engine.join("panel-action-receipt.json"), receipt.to_string()).expect("a receipt");
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("no request");
        });
        let (status, preferences) = files.act(&["set-theme".into(), "dark".into()]);
        worker.join().expect("the engine thread");
        assert_eq!(status, "done");
        assert_eq!(preferences.and_then(|p| p.get("revision").cloned()), Some(json!(7)));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn an_action_claimed_by_a_plugin_that_quit_is_given_up_and_the_next_goes_out() {
        let folder = folder().with_extension("claimed");
        std::fs::create_dir_all(&folder).expect("a folder");
        let snapshot = folder.join("panel-view.json");
        std::fs::write(&snapshot, b"{}").expect("a snapshot");
        let args = vec![
            "app".to_string(),
            "--plugin".into(),
            "/x/starmeter.30s.sh".into(),
            "--snapshot".into(),
            snapshot.to_string_lossy().into_owned(),
        ];
        let mut files = Files::from_args(&args).expect("panel mode");
        files.claimed_limit = Duration::from_secs(1);
        let files = std::sync::Arc::new(files);
        // The plugin claims the first action and quits without a receipt; it answers the second.
        let engine = folder.clone();
        let worker = std::thread::spawn(move || {
            let request = engine.join("panel-action.json");
            let mut seen = 0;
            for _ in 0..400 {
                if let Some(record) = read(&request) {
                    let _ = std::fs::remove_file(&request);
                    seen += 1;
                    if seen == 2 {
                        let receipt = json!({"schema": 1, "id": record["id"], "status": "done"});
                        std::fs::write(engine.join("panel-action-receipt.json"), receipt.to_string())
                            .expect("a receipt");
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("no second request");
        });
        let started = Instant::now();
        assert_eq!(files.act(&["open-settings".into()]).0, "failed");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(files.act(&["open-settings".into()]).0, "done");
        worker.join().expect("the engine thread");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn snapshot_readonly_does_not_silence_desktop_watcher() {
        let folder = folder().with_extension("readonly");
        std::fs::create_dir_all(&folder).expect("a folder");
        let snapshot = folder.join("panel-view.json");
        std::fs::write(&snapshot, r#"{"schema":1,"entries":[{"id":"v1"}]}"#).expect("v1");
        let args = vec![
            "app".to_string(),
            "--plugin".into(),
            "/x/starmeter.30s.sh".into(),
            "--snapshot".into(),
            snapshot.to_string_lossy().into_owned(),
        ];
        let files = Files::from_args(&args).expect("panel mode");
        assert_eq!(files.snapshot()["entries"][0]["id"], json!("v1"));
        let before_seen = *files.seen.lock().expect("seen");
        // Replace with a distinct mtime so the watcher sees the update.
        std::thread::sleep(Duration::from_millis(20));
        write_private(&snapshot, &json!({"schema": 1, "entries": [{"id": "v2"}]}));
        let fresh = files.snapshot_readonly();
        assert_eq!(fresh["entries"][0]["id"], json!("v2"));
        let after_seen = *files.seen.lock().expect("seen");
        assert_eq!(before_seen, after_seen, "snapshot_readonly must not advance seen (LIVE-SNAPSHOT-1)");
        let current = modified(&files.snapshot);
        assert!(current.is_some() && current != after_seen, "desktop watcher must still detect the new snapshot");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn turns_and_pending_marks_running_zero_request_turns_pending() {
        let folder = folder().with_extension("pending");
        std::fs::create_dir_all(&folder).expect("a folder");
        let snapshot = folder.join("panel-view.json");
        std::fs::write(&snapshot, b"{}").expect("a snapshot");
        let sessions = json!({
            "payload": {
                "sessions": [
                    {"id": "s-new", "state": "running", "turns": [{"at": 1700000100.0, "requests": 0}]},
                    {"id": "s-busy", "state": "running", "turns": [{"at": 1700000050.0, "requests": 3}]},
                    {"id": "s-idle", "state": "idle", "turns": [{"at": 1700000010.0, "requests": 0}]}
                ]
            }
        });
        std::fs::write(folder.join("sessions.json"), sessions.to_string()).expect("sessions");
        let args = vec![
            "app".to_string(),
            "--plugin".into(),
            "/x/starmeter.30s.sh".into(),
            "--snapshot".into(),
            snapshot.to_string_lossy().into_owned(),
        ];
        let files = Files::from_args(&args).expect("panel mode");
        let (turns, pending) = files.turns_and_pending();
        assert_eq!(turns.get("s-new"), Some(&json!(1700000100.0)));
        assert_eq!(turns.get("s-busy"), Some(&json!(1700000050.0)));
        assert_eq!(pending, vec!["s-new".to_string()], "only running 0-request turns are pending (LIVE-TURN-1)");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn live_wake_hits_every_poll_tick_across_intervals_and_deduplicates_concurrent_viewers() {
        // LIVE-POLL-1 & LIVE-POLL-2: cover slow plugin writebacks including 0.4-1.0s at 1s and 1.3-2.0s at 2s.
        for (interval, write_delay_ms) in [
            (1.0_f64, 350_u64),
            (1.0, 450),
            (1.0, 700),
            (1.0, 950),
            (2.0, 750),
            (2.0, 1500),
            (2.0, 1900),
            (5.0, 350),
            (5.0, 750),
            (5.0, 1500),
        ] {
            let folder = folder().with_extension(format!("poll-{}-{}", interval as u64, write_delay_ms));
            std::fs::create_dir_all(&folder).expect("a folder");
            let snapshot = folder.join("panel-view.json");
            std::fs::write(&snapshot, b"{}").expect("a snapshot");
            let args = vec![
                "app".to_string(),
                "--plugin".into(),
                "/x/starmeter.30s.sh".into(),
                "--snapshot".into(),
                snapshot.to_string_lossy().into_owned(),
            ];
            let files = Files::from_args(&args).expect("panel mode");
            let request = folder.join("panel-action.json");
            let base = 1_700_000_000_000_u64;
            let step_ms = (interval * 1000.0) as u64 + 30;
            let mut mtime = base - 10_000;
            // Single viewer polling every `interval + 30ms` with `write_delay_ms` plugin writeback: must wake every tick.
            for tick in 0..5_u64 {
                let t = base + tick * step_ms;
                assert!(
                    files.request_live_if_stale_at(interval, t, Some(mtime)),
                    "interval {interval}s delay {write_delay_ms}ms tick {tick} must wake"
                );
                let _ = std::fs::remove_file(&request);
                // Second concurrent viewer polling 120ms later during the same interval is deduplicated.
                assert!(
                    !files.request_live_if_stale_at(interval, t + 120, Some(mtime)),
                    "interval {interval}s concurrent viewer must be deduplicated"
                );
                // Plugin writes the updated snapshot after `write_delay_ms`.
                mtime = t + write_delay_ms;
                files.note_snapshot_mtime_ms(mtime);
            }
            // A subsequent external refresh writing a fresh snapshot 200ms before the next poll skips a redundant wake.
            let next_t = base + 5 * step_ms;
            let external_mtime = (next_t - 200).max(mtime + 1);
            assert!(
                !files.request_live_if_stale_at(interval, next_t, Some(external_mtime)),
                "interval {interval}s delay {write_delay_ms}ms fresh external write must skip redundant wake"
            );
            let _ = std::fs::remove_dir_all(folder);
        }
    }

    #[test]
    #[cfg(unix)]
    fn history_context_sources_config_local_sh_with_comments_and_home_expansion() {
        let root = folder().with_extension("hist-ctx");
        let state = root.join("state");
        std::fs::create_dir_all(&state).expect("state dir");
        let snapshot = root.join("panel-view.json");
        std::fs::write(&snapshot, b"{}").expect("snapshot");
        std::fs::write(
            state.join("config.local.sh"),
            "export OCX_TIMEZONE=\"Asia/Taipei\"  # Default: system timezone.\nexport CODEX_HOME=\"$HOME/custom-codex\"  # Custom path\n",
        )
        .expect("config.local.sh");
        let args = vec![
            "app".to_string(),
            "--plugin".into(),
            "/x/starmeter.30s.sh".into(),
            "--snapshot".into(),
            snapshot.to_string_lossy().into_owned(),
            "--state-dir".into(),
            state.to_string_lossy().into_owned(),
        ];
        let files = Files::from_args(&args).expect("panel mode");
        let (codex_home, tz) = files.history_context();
        assert_eq!(tz.as_deref(), Some("Asia/Taipei"));
        let expected_codex = PathBuf::from(std::env::var("HOME").expect("HOME")).join("custom-codex");
        assert_eq!(codex_home.as_deref(), Some(expected_codex.as_path()));
        let _ = std::fs::remove_dir_all(root);
    }
}
