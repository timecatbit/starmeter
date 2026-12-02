//! Compact snapshot written for native macOS Desktop WidgetKit (`StarmeterWidget.appex`): carries today's summary,
//! redacted API remaining balances / spend, subscription progress, and top tools — never keys, prompts, or paths.

use std::path::{Path, PathBuf};

use crate::dashboard::summary_parts;
use crate::files;
use crate::hub_sync::collect_balances_and_subscriptions;
use crate::json::{Json, Object};
use crate::object;
use crate::py;
use crate::runtime::{Runtime, now};

const APP_GROUP_DIR: &str = "group.com.timecatbit.token-monitor";

pub fn snapshot_path(state_dir: &Path) -> PathBuf {
    state_dir.join("widget-snapshot.json")
}

fn app_group_snapshot_path(home: &str) -> Option<PathBuf> {
    let dir = Path::new(home).join("Library/Group Containers").join(APP_GROUP_DIR);
    dir.is_dir().then(|| dir.join("widget-snapshot.json"))
}

fn format_tokens(n: f64) -> String {
    if n >= 1e9 {
        format!("{:.2}B", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.2}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.1}K", n / 1e3)
    } else {
        format!("{}", n.round() as i64)
    }
}

fn format_money(cost_usd: Option<f64>, unit: &Object) -> String {
    let Some(usd) = cost_usd else { return "—".into() };
    let symbol = unit.get("symbol").and_then(Json::as_str).unwrap_or("$");
    let rate = unit.get("rate").and_then(Json::number).unwrap_or(1.0);
    let v = usd * rate;
    if v >= 100.0 {
        format!("{symbol}{v:.0}")
    } else if v >= 10.0 {
        format!("{symbol}{v:.1}")
    } else {
        format!("{symbol}{v:.2}")
    }
}

/// Builds the sanitized WidgetKit snapshot from the current dashboard and cached resource entries.
pub fn build_snapshot(runtime: &Runtime, dashboard: &Object) -> Object {
    let unit = dashboard.get("currency").and_then(Json::as_object).cloned().unwrap_or_default();
    let parts = summary_parts(dashboard);
    let mut total_tokens = 0.0_f64;
    let mut total_requests = 0i64;
    let mut total_cost = 0.0_f64;
    let mut has_cost = false;
    let mut tools_rows: Vec<(f64, f64, Object)> = Vec::new();

    for part in &parts {
        if part.get("available") != Some(&Json::Bool(true)) {
            continue;
        }
        let tok = part.get("tokens").and_then(Json::number).unwrap_or(0.0);
        let req = part.get("requests").and_then(Json::integer).unwrap_or(0);
        let cost = part.get("cost").and_then(Json::number);
        total_tokens += tok;
        total_requests += req;
        if let Some(c) = cost {
            total_cost += c;
            has_cost = true;
        }
        if tok > 0.0 || req > 0 {
            let id = part.get("id").and_then(Json::as_str).unwrap_or("");
            let name = part.get("name").and_then(Json::as_str).unwrap_or(id);
            tools_rows.push((
                cost.unwrap_or(-1.0),
                tok,
                object! {
                    "id" => id,
                    "name" => name,
                    "costText" => format_money(cost, &unit),
                    "tokensText" => format_tokens(tok),
                    "requests" => req,
                },
            ));
        }
    }
    tools_rows.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
    tools_rows.truncate(6);

    let (balances, subscriptions) = collect_balances_and_subscriptions(runtime);
    let range_label = dashboard.get("rangeLabel").and_then(Json::as_str).unwrap_or("今天");
    let devices = dashboard.get("devices").and_then(Json::integer).map(|n| n + 1).unwrap_or(1);

    object! {
        "schema" => 1,
        "updatedAt" => now(),
        "rangeLabel" => range_label,
        "today" => object! {
            "costText" => format_money(has_cost.then_some(total_cost), &unit),
            "tokensText" => format_tokens(total_tokens),
            "requests" => total_requests,
            "devices" => devices,
        },
        "apiBalances" => Json::Array(balances),
        "subscriptions" => Json::Array(subscriptions),
        "tools" => Json::Array(tools_rows.into_iter().map(|(_, _, o)| Json::Object(o)).collect()),
    }
}

/// Atomically writes `widget-snapshot.json` into `<state_dir>` (and App Group container when present), skipping
/// disk writes when the content hasn't changed.
pub fn write_snapshot(runtime: &Runtime, dashboard: &Object) {
    let mut payload = build_snapshot(runtime, dashboard);
    // Hash without `updatedAt` so identical renders don't churn disk.
    let mut comparable = payload.clone();
    comparable.remove("updatedAt");
    let content_hash = py::sha256_hex(Json::Object(comparable).serialized().as_bytes());
    payload.insert("hash", content_hash.as_str());

    let state_dir = Path::new(&runtime.state_dir);
    let target = snapshot_path(state_dir);
    let unchanged = std::fs::read(&target)
        .ok()
        .and_then(|d| Json::parse(&d).ok())
        .and_then(|v| v.as_object()?.get("hash")?.as_str().map(String::from))
        .is_some_and(|prev| prev == content_hash);
    if unchanged {
        return;
    }

    let bytes = Json::Object(payload).serialized().into_bytes();
    let _ = files::make_directory(state_dir, 0o700);
    let _ = files::replace_atomically(&target, &bytes, ".widget-", || Ok(()));
    if let Some(group_target) = app_group_snapshot_path(&runtime.home) {
        let _ = files::replace_atomically(&group_target, &bytes, ".widget-", || Ok(()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_writes_deduplicated_widget_snapshot() {
        let dir = std::env::temp_dir().join(format!("starmeter-widget-{}", crate::runtime::random_hex(8)));
        let state = dir.join("state");
        let cache = dir.join("cache");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        let mut env = std::collections::HashMap::new();
        env.insert("HOME".into(), dir.to_string_lossy().into_owned());
        env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
        env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
        let rt = Runtime::new(env, "starmeter");
        let dash = object! {
            "rangeLabel" => "今天",
            "currency" => object! { "symbol" => "$", "rate" => 1.0 },
            "providers" => Json::Array(vec![object! {
                "id" => "claude", "name" => "Claude", "available" => true, "summaryIncluded" => true,
                "tokens" => 1500000, "requests" => 12, "cost" => 4.25,
            }.into()]),
        };
        write_snapshot(&rt, &dash);
        let text = std::fs::read_to_string(snapshot_path(&state)).unwrap();
        let parsed = Json::parse_str(&text).unwrap();
        let obj = parsed.as_object().unwrap();
        let today = obj.get("today").unwrap().as_object().unwrap();
        assert_eq!(today.get("costText").and_then(Json::as_str), Some("$4.25"));
        assert_eq!(today.get("tokensText").and_then(Json::as_str), Some("1.50M"));
        assert_eq!(today.get("requests").and_then(Json::integer), Some(12));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
