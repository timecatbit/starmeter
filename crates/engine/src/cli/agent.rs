//! Headless multi-machine probe (`starmeter agent`): turns any Linux server, SSH workstation, or Mac/Windows box
//! into a low-overhead Komari-style node reporting local AI tool usage, active sessions, and live Token/s to a
//! self-hosted Starmeter Hub (`crates/hub`).

use starmeter_core::hub_reporter::Reporter;
use std::path::Path;
use std::time::{Duration, Instant};

use starmeter_core::discovery;
use starmeter_core::hub_sync::{self, HubConfig};
use starmeter_core::json::Json;
use starmeter_core::preferences;
use starmeter_core::runtime::Runtime;

pub fn run_agent_command(runtime: &Runtime, args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("init") => cmd_init(runtime, &args[1..]),
        Some("run") => cmd_run(runtime, &args[1..]),
        Some("status") => cmd_status(runtime),
        Some("live") => cmd_live(runtime, &args[1..]),
        Some("leave") => cmd_leave(runtime),
        Some("install-service") => cmd_install_service(&args[1..]),
        Some("-h" | "--help" | "help") | None => {
            print_help();
            0
        }
        Some(other) => {
            eprintln!("starmeter agent: unknown subcommand '{other}' (try `starmeter agent --help`)");
            2
        }
    }
}

fn print_help() {
    println!(
        "starmeter agent {} — background reporter for self-hosted Starmeter Hub\n\n\
         Usage:\n  \
           starmeter agent init --hub <URL> --token <TOKEN> [--name <NAME>] [--pull | --push-only] [--no-live]\n  \
           starmeter agent run [--interval <SECS>] [--usage-interval <SECS>] [--no-live] [--once]\n  \
           starmeter agent live [on | off]\n  \
           starmeter agent status\n  \
           starmeter agent leave\n  \
           starmeter agent install-service [--system] [--no-live] [--interval <SECS>] [--usage-interval <SECS>]\n\n\
         Example (Linux server):\n  \
           starmeter agent init --hub https://hub.example.com --token <AGENT_TOKEN> --name gpu-node-01\n  \
           starmeter agent install-service",
        starmeter_core::VERSION
    );
}

fn ensure_initialized(runtime: &Runtime) {
    let state = Path::new(&runtime.state_dir);
    if !state.join("preferences.json").exists() {
        discovery::initialize(&runtime.state_dir, &runtime.detected_modules());
    }
}

fn cmd_init(runtime: &Runtime, args: &[String]) -> i32 {
    let mut url = String::new();
    let mut token = String::new();
    let mut name: Option<String> = None;
    let mut pull_flag: Option<bool> = None;
    let mut live_flag: Option<bool> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--hub" | "--url" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    url = v.clone();
                }
            }
            "--token" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    token = v.clone();
                }
            }
            "--name" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    name = Some(v.clone());
                }
            }
            "--pull" => pull_flag = Some(true),
            "--push-only" => pull_flag = Some(false),
            // Kept with the connection: the Hub's 实时 never speeds this computer up (UX-13).
            "--no-live" => live_flag = Some(false),
            "--live" => live_flag = Some(true),
            other => {
                eprintln!("starmeter agent init: unknown option '{other}'");
                return 2;
            }
        }
        i += 1;
    }
    let url = url.trim().to_string();
    let token = token.trim().to_string();
    if url.is_empty() || token.is_empty() {
        eprintln!("starmeter agent init: --hub <URL> and --token <TOKEN> are required");
        return 2;
    }
    if url.starts_with("http://") && !starmeter_core::host::local_address(&url) {
        eprintln!(
            "Warning: connecting over plain HTTP ({url}); token and usage data will be sent unencrypted. Use HTTPS or a VPN/LAN."
        );
    }
    ensure_initialized(runtime);
    if let Some(dev_name) = name {
        let _ = preferences::update(Path::new(&runtime.state_dir), "device-name", Some(dev_name.trim()), None);
    }
    // Preserve `pull: true` when re-running `agent init` on a desktop machine that already pulls from Hub (`DEV-6`).
    let existing_pull = hub_sync::load_config(Path::new(&runtime.state_dir)).map(|c| c.pull).unwrap_or(false);
    let pull = pull_flag.unwrap_or(existing_pull);
    let live = live_flag.unwrap_or_else(|| hub_sync::load_config(Path::new(&runtime.state_dir)).is_none_or(|c| c.live));
    let cfg = HubConfig { url, token, pull, live };
    if let Err(err) = hub_sync::test_connection(&cfg) {
        eprintln!("starmeter agent init: failed to reach Hub: {}", super::english::translate(&err));
        return 1;
    }
    if let Err(err) = hub_sync::save_config(Path::new(&runtime.state_dir), &cfg) {
        eprintln!("starmeter agent init: failed to save config: {err}");
        return 1;
    }
    println!(
        "Initialized Starmeter agent '{}' (id: {}) -> {}",
        runtime.device_name(),
        runtime.device_id(),
        cfg.display_url()
    );
    println!(
        "Run `starmeter agent run --once` to test immediately, or `starmeter agent install-service` to generate a background service file."
    );
    0
}

/// Whether the Hub may ask this computer for 实时 (every 2 s while someone watches), kept until changed: as the app's
/// 允许在 Hub 上实时查看, for a computer with the command line alone (UX-13).
fn cmd_live(runtime: &Runtime, args: &[String]) -> i32 {
    let state = Path::new(&runtime.state_dir);
    let Some(mut cfg) = hub_sync::load_config(state) else {
        println!("Starmeter agent is not configured. Run `starmeter agent init --hub <URL> --token <TOKEN>`.");
        return 1;
    };
    match args.first().map(String::as_str) {
        None => {
            println!("Live   : {}", if cfg.live { "allowed" } else { "off" });
            return 0;
        }
        Some("on") => cfg.live = true,
        Some("off") => cfg.live = false,
        Some(other) => {
            eprintln!("starmeter agent live: expected on or off, not '{other}'");
            return 2;
        }
    }
    if let Err(err) = hub_sync::save_config(state, &cfg) {
        eprintln!("starmeter agent live: failed to save config: {err}");
        return 1;
    }
    println!("Live view on the Hub: {}", if cfg.live { "allowed" } else { "off" });
    0
}

fn cmd_leave(runtime: &Runtime) -> i32 {
    let state = Path::new(&runtime.state_dir);
    if hub_sync::load_config(state).is_none() {
        println!("Starmeter agent is not configured.");
        return 0;
    }
    let code = match hub_sync::disconnect(runtime) {
        Ok(()) => {
            println!(
                "Removed '{}' ({}) from Hub and cleared local agent config.",
                runtime.device_name(),
                runtime.device_id()
            );
            0
        }
        Err(err) => {
            eprintln!("Cleared local agent config, but failed to delete record from Hub: {err}");
            1
        }
    };
    print_service_removal();
    code
}

/// After leaving, the service install-service wrote keeps restarting `agent run` every 10 s with "Hub not configured":
/// say how to stop and remove it (UX-10).
fn print_service_removal() {
    let home = std::env::var("HOME").unwrap_or_default();
    let user_unit = Path::new(&home).join(".config/systemd/user/starmeter-agent.service");
    let system_unit = Path::new("/etc/systemd/system/starmeter-agent.service");
    let launch_agent = Path::new(&home).join("Library/LaunchAgents/com.timecatbit.starmeter-agent.plist");
    if user_unit.is_file() {
        println!(
            "Stop and remove its service:\n  systemctl --user disable --now starmeter-agent && rm \"{}\"",
            user_unit.display()
        );
    }
    if system_unit.is_file() {
        println!(
            "Stop and remove its service:\n  sudo systemctl disable --now starmeter-agent && sudo rm \"{}\"",
            system_unit.display()
        );
    }
    if launch_agent.is_file() {
        println!("Stop and remove its service:\n  launchctl unload -w \"{0}\" && rm \"{0}\"", launch_agent.display());
    }
}

fn cmd_status(runtime: &Runtime) -> i32 {
    let state = Path::new(&runtime.state_dir);
    let cache = Path::new(&runtime.cache_dir);
    let Some(cfg) = hub_sync::load_config(state) else {
        println!("Starmeter agent is not configured. Run `starmeter agent init --hub <URL> --token <TOKEN>`.");
        return 1;
    };
    let sync = hub_sync::load_sync_state(cache);
    let pacing = runtime.read_cache("hub-pacing");
    if let (Some(mode), Some(next)) =
        (pacing.get("mode").and_then(Json::as_str), pacing.get("next").and_then(Json::integer))
    {
        println!("Mode   : {mode} ({next}s)");
    }
    println!("Device : {} ({})", runtime.device_name(), runtime.device_id());
    println!("Hub    : {}", cfg.base_url());
    println!("Pull   : {}", if cfg.pull { "enabled" } else { "push-only" });
    println!("Live   : {}", if cfg.live { "allowed" } else { "off (this computer declined)" });
    // A failed heartbeat is the error to show, and an agent that stopped says so: the sync's state kept saying
    // "ok (last synced …)" after the Hub went away or its Key changed (UX-3).
    let now = starmeter_core::runtime::now();
    let (beat_at, beat_err) = hub_sync::beat_state(cache);
    let pace = pacing.get("next").and_then(Json::integer).unwrap_or(10).max(1) as f64;
    // SwiftBar beats only when its plugin refreshes, minutes apart.
    let quiet = if pace >= 60.0 { 420.0 } else { pace * 3.0 + 30.0 };
    if let Some(err) = beat_err.or_else(|| sync.get("lastError").and_then(Json::as_str).map(str::to_string)) {
        println!("Status : error ({})", super::english::translate(&err));
        return 1;
    }
    if let Some(at) = beat_at.filter(|at| now - at > quiet) {
        println!("Status : not running (last heartbeat {}s ago)", (now - at).max(0.0) as i64);
        return 1;
    }
    if let Some(ok_at) = sync.get("lastOkAt").and_then(Json::number) {
        let ago = (now - ok_at).max(0.0) as i64;
        println!("Status : ok (last synced {ago}s ago)");
    } else {
        println!("Status : never synced yet");
    }
    0
}

/// Seconds given for an option, held within what the agent allows; a number outside it, or none, is said rather than
/// silently changed (UX-34).
fn seconds(option: &str, value: Option<&String>, default: u64, low: u64, high: u64) -> u64 {
    let Some(given) = value.and_then(|value| value.parse::<u64>().ok()) else {
        eprintln!("starmeter agent run: {option} needs a number of seconds; using {default}");
        return default;
    };
    let held = given.clamp(low, high);
    if held != given {
        eprintln!("starmeter agent run: {option} {given} is outside {low}–{high}; using {held}");
    }
    held
}

fn cmd_run(runtime: &Runtime, args: &[String]) -> i32 {
    let mut heartbeat_secs = 10u64;
    let mut usage_secs = 60u64;
    let mut once = false;
    let mut no_live = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--interval" => {
                i += 1;
                heartbeat_secs = seconds("--interval", args.get(i), 10, 5, 60);
            }
            "--usage-interval" => {
                i += 1;
                usage_secs = seconds("--usage-interval", args.get(i), 60, 60, 1800);
            }
            "--no-live" => no_live = true,
            "--once" => once = true,
            other => {
                eprintln!("starmeter agent run: unknown option '{other}'");
                return 2;
            }
        }
        i += 1;
    }
    ensure_initialized(runtime);
    if !runtime.hub_configured() {
        eprintln!(
            "starmeter agent run: Hub not configured. Run `starmeter agent init --hub <URL> --token <TOKEN>` first."
        );
        return 1;
    }

    // On a Mac with the app the command line shares its state folder and so its device id: while the app (or another
    // agent) reports this computer, one more report would count it twice (UX-35).
    let state = Path::new(&runtime.state_dir);
    let reported_elsewhere = || hub_sync::lease_holder(state, starmeter_core::runtime::now()).is_some();
    const ELSEWHERE: &str = "starmeter agent run: another Starmeter on this computer (the app, or an agent) already reports it to the Hub as this device";
    let mut reporter = if once { Reporter::default() } else { Reporter::daemon() };
    if once && reported_elsewhere() {
        eprintln!("{ELSEWHERE}; nothing sent.");
        return 0;
    }
    if once {
        return match reporter
            .beat(runtime, heartbeat_secs, no_live, false)
            .and_then(|_| hub_sync::sync_report(runtime, true))
        {
            Ok(_) => {
                println!("Synced device '{}' usage to Starmeter Hub.", runtime.device_name());
                0
            }
            Err(err) => {
                eprintln!("starmeter agent: {err}");
                1
            }
        };
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<bool>(1);
    std::thread::scope(move |scope| {
        scope.spawn(move || {
            while let Ok(force) = rx.recv() {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hub_sync::sync_report(runtime, force))) {
                    Ok(Ok(_)) => {}
                    Ok(Err(err)) => eprintln!("starmeter agent: {err}"),
                    Err(panic) => eprintln!("starmeter agent sync panicked: {}", panic_message(&panic)),
                }
            }
        });
        let mut last_check = None;
        let mut needs_initial_sync = true;
        let mut waiting_said = false;
        while runtime.hub_configured() {
            if reported_elsewhere() {
                if !waiting_said {
                    eprintln!("{ELSEWHERE}; waiting until it stops.");
                    waiting_said = true;
                }
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
            waiting_said = false;
            let tick = Instant::now();
            let beat_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                reporter.beat(runtime, heartbeat_secs, no_live, false)
            }));
            if let Ok(outcome) = &beat_result {
                hub_sync::record_beat(
                    Path::new(&runtime.cache_dir),
                    outcome.as_ref().map(|_| ()).map_err(String::as_str),
                );
            }
            let next = match beat_result {
                Ok(Ok(reply)) => {
                    let force_sync = reply.send_usage || needs_initial_sync;
                    if (force_sync || last_check.is_none_or(|last: Instant| last.elapsed().as_secs() >= usage_secs))
                        && tx.try_send(force_sync).is_ok()
                    {
                        last_check = Some(tick);
                        needs_initial_sync = false;
                    }
                    reply.next
                }
                Ok(Err(err)) => {
                    eprintln!("starmeter agent: {err}");
                    reporter.retry_delay()
                }
                Err(panic) => {
                    eprintln!("starmeter agent heartbeat panicked: {}", panic_message(&panic));
                    reporter = Reporter::daemon();
                    reporter.retry_delay()
                }
            };
            std::thread::sleep(Duration::from_secs(next).saturating_sub(tick.elapsed()));
        }
        hub_sync::release_primary_lease(Path::new(&runtime.state_dir));
    });
    0
}

/// Resolves a stable `starmeter` command + prefix arguments for systemd/launchd (`HUB-8`, `HUB-20`):
/// - Prefers stable PATH / package paths (`/usr/bin/starmeter`, `/opt/homebrew/bin/starmeter`,
///   `/home/linuxbrew/.linuxbrew/bin/starmeter`, `/usr/local/bin/starmeter`) so Homebrew/Linuxbrew upgrades
///   don't break pinned Cellar paths and `.deb` wrappers invoke CLI mode properly.
/// - When falling back to `starmeter-engine`, automatically prepends `"cli"` so the engine enters CLI mode.
fn resolve_service_command() -> (String, Vec<&'static str>) {
    for candidate in [
        "/usr/bin/starmeter",
        "/opt/homebrew/bin/starmeter",
        "/home/linuxbrew/.linuxbrew/bin/starmeter",
        "/usr/local/bin/starmeter",
    ] {
        if Path::new(candidate).is_file() {
            return (candidate.to_string(), vec!["agent", "run"]);
        }
    }
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok().or(Some(p)))
        .unwrap_or_else(|| std::path::PathBuf::from("starmeter"));
    let base = exe.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let exe_str = exe.to_string_lossy().into_owned();
    if base.starts_with("starmeter-engine") {
        (exe_str, vec!["cli", "agent", "run"])
    } else {
        (exe_str, vec!["agent", "run"])
    }
}

#[cfg(target_os = "linux")]
fn systemd_quote(arg: &str) -> String {
    let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    format!("\"{escaped}\"")
}

/// Looks up a Linux user's real home directory from `/etc/passwd` so `sudo starmeter agent install-service --system`
/// writes the target user's `HOME` instead of `sudo`'s reset `/root` (`HUB-20`).
#[cfg(target_os = "linux")]
fn linux_user_home(username: &str) -> Option<String> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in passwd.lines() {
        let mut fields = line.split(':');
        let name = fields.next()?;
        if name == username {
            // format: name:pw:uid:gid:gecos:home:shell
            return fields.nth(4).map(str::trim).filter(|h| !h.is_empty()).map(ToString::to_string);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// install-service's options: whether for the whole system, and the service's own `agent run` options, so a server
/// can keep 实时 off or set its pace (UX-13). One not known is an error, not dropped.
fn service_options(args: &[String]) -> Result<(bool, Vec<String>), String> {
    let mut system_wide = false;
    let mut run_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--system" => system_wide = true,
            "--no-live" => run_args.push("--no-live".to_string()),
            flag @ ("--interval" | "--usage-interval") => {
                i += 1;
                let value = args
                    .get(i)
                    .filter(|value| value.parse::<u64>().is_ok())
                    .ok_or_else(|| format!("{flag} needs a number of seconds"))?;
                run_args.extend([flag.to_string(), value.clone()]);
            }
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }
    Ok((system_wide, run_args))
}

fn cmd_install_service(args: &[String]) -> i32 {
    let (system_wide, run_args) = match service_options(args) {
        Ok(options) => options,
        Err(err) => {
            eprintln!("starmeter agent install-service: {err}");
            return 2;
        }
    };
    let (exe_str, sub_args) = resolve_service_command();
    let sub_args: Vec<String> = sub_args.iter().map(|arg| arg.to_string()).chain(run_args).collect();

    #[cfg(target_os = "linux")]
    {
        let mut exec_parts = vec![systemd_quote(&exe_str)];
        exec_parts.extend(sub_args.iter().map(|s| s.to_string()));
        let exec_start = exec_parts.join(" ");
        let mut user_lines = String::new();
        if system_wide {
            let target_user = std::env::var("SUDO_USER")
                .ok()
                .filter(|u| !u.trim().is_empty() && u != "root")
                .or_else(|| std::env::var("USER").ok().filter(|u| !u.trim().is_empty()));
            let resolved_home = target_user
                .as_deref()
                .and_then(linux_user_home)
                .or_else(|| std::env::var("HOME").ok().filter(|h| !h.trim().is_empty()));
            if let Some(user) = target_user {
                user_lines.push_str(&format!("User={user}\n"));
            }
            if let Some(home) = resolved_home {
                user_lines.push_str(&format!("Environment=HOME={}\n", systemd_quote(&home)));
            }
        }
        let unit = format!(
            "[Unit]\n\
             Description=Starmeter Headless Usage Agent\n\
             After=network-online.target\n\
             Wants=network-online.target\n\n\
             [Service]\n\
             Type=simple\n\
             {user_lines}\
             ExecStart={exec_start}\n\
             Restart=always\n\
             RestartSec=10\n\n\
             [Install]\n\
             WantedBy={}\n",
            if system_wide { "multi-user.target" } else { "default.target" }
        );
        let target = if system_wide {
            std::path::PathBuf::from("/etc/systemd/system/starmeter-agent.service")
        } else {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            std::path::PathBuf::from(home).join(".config/systemd/user/starmeter-agent.service")
        };
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(err) = std::fs::write(&target, unit) {
            eprintln!("starmeter agent install-service: failed to write {}: {err}", target.display());
            return 1;
        }
        println!("Installed systemd service: {}", target.display());
        if system_wide {
            println!(
                "Enable & start with:\n  sudo systemctl daemon-reload && sudo systemctl enable --now starmeter-agent"
            );
        } else {
            println!(
                "Enable & start with:\n  systemctl --user daemon-reload && systemctl --user enable --now starmeter-agent"
            );
            println!("Keep running after logout:\n  loginctl enable-linger $USER");
        }
        0
    }

    #[cfg(target_os = "macos")]
    {
        // A LaunchAgent is per user; --system meant for Linux was written as one without a word (UX-34).
        if system_wide {
            eprintln!(
                "starmeter agent install-service: --system is for Linux (systemd); on macOS the agent runs as your own LaunchAgent. Run it without --system."
            );
            return 2;
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        let plist_path =
            std::path::PathBuf::from(&home).join("Library/LaunchAgents/com.timecatbit.starmeter-agent.plist");
        if let Some(parent) = plist_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut program_args = format!("<string>{}</string>", xml_escape(&exe_str));
        for a in &sub_args {
            program_args.push_str(&format!("<string>{}</string>", xml_escape(a)));
        }
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>\n\
               <key>Label</key><string>com.timecatbit.starmeter-agent</string>\n\
               <key>ProgramArguments</key><array>{program_args}</array>\n\
               <key>RunAtLoad</key><true/>\n\
               <key>KeepAlive</key><true/>\n\
             </dict></plist>\n"
        );
        if let Err(err) = std::fs::write(&plist_path, plist) {
            eprintln!("starmeter agent install-service: failed to write {}: {err}", plist_path.display());
            return 1;
        }
        println!("Installed LaunchAgent: {}", plist_path.display());
        println!("Load with:\n  launchctl load -w \"{}\"", plist_path.display());
        0
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (system_wide, exe_str, sub_args);
        eprintln!("starmeter agent install-service is supported on Linux (systemd) and macOS (launchd).");
        1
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_service_keeps_the_run_options_and_refuses_unknown_ones() {
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let (system, run) = service_options(&args(&["--no-live", "--interval", "30", "--system"])).unwrap();
        assert!(system);
        assert_eq!(run, args(&["--no-live", "--interval", "30"]));
        assert!(service_options(&args(&["--interval"])).is_err());
        assert!(service_options(&args(&["--interval", "soon"])).is_err());
        assert!(service_options(&args(&["--once"])).is_err(), "not for a service");
    }
}
