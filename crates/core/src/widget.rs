//! Compact snapshot written for native macOS Desktop WidgetKit (`StarmeterWidget.appex`): carries today's summary,
//! redacted API remaining balances / spend, subscription progress, and top tools — never keys, prompts, or paths.

use std::path::{Path, PathBuf};

use crate::dashboard::{summary_cost_value, summary_parts};
use crate::files;
use crate::hub_sync::extract_balances_and_subscriptions;
use crate::json::{Json, Object};
use crate::object;
use crate::py;
use crate::runtime::{Runtime, now};

pub fn snapshot_path(state_dir: &Path) -> PathBuf {
    state_dir.join("widget-snapshot.json")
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

/// Matches panel Summary currency formatting (`WID-6`): always two decimals like `$12.34` / `$1234.56`.
fn format_money(cost_usd: Option<f64>, unit: &Object) -> String {
    let Some(usd) = cost_usd else { return "—".into() };
    let symbol = unit.get("symbol").and_then(Json::as_str).unwrap_or("$");
    let rate = unit.get("rate").and_then(Json::number).unwrap_or(1.0);
    format!("{symbol}{:.2}", usd * rate)
}

pub(crate) fn read_language(state_dir: &Path) -> String {
    match std::fs::read_to_string(state_dir.join("language")).ok().as_deref().map(str::trim) {
        Some("zh") => "zh".into(),
        Some("zh-Hant") => "zh-Hant".into(),
        Some("en") => "en".into(),
        _ => crate::desktop::system_language().into(),
    }
}

/// Builds the sanitized WidgetKit snapshot from today's usage and already-built panel entries (ZERO nested
/// `runtime.render()` calls; `WID-1`, `WID-2`, `WID-4`, `WID-5`, `WID-6`).
pub fn build_snapshot(runtime: &Runtime, dashboard: &Object, entries: &[Json]) -> Object {
    let unit = dashboard.get("currency").and_then(Json::as_object).cloned().unwrap_or_default();
    let is_today = dashboard.get("rangeKey").and_then(Json::as_str) == Some("today");
    let scope_is_all = matches!(dashboard.get("deviceScope").and_then(Json::as_str), None | Some("all") | Some(""));

    let mut total_tokens = 0.0_f64;
    let mut total_requests = 0i64;
    let mut total_cost = 0.0_f64;
    let mut has_cost = false;
    let mut partial = false;
    let mut tools_rows: Vec<(f64, f64, Object)> = Vec::new();
    let mut devices = 1i64;
    // Whether today's figures were read at all: after midnight, before the day's first read, they weren't, and the
    // widget said "— · 0 次" with a fresh time, as a day with no use (UX-23).
    let mut known = false;

    if is_today && scope_is_all {
        known = true;
        let parts = summary_parts(dashboard);
        for part in &parts {
            if part.get("available") != Some(&Json::Bool(true)) {
                partial = true;
                continue;
            }
            let tok = part.get("tokens").and_then(Json::number).unwrap_or(0.0);
            let req = part.get("requests").and_then(Json::integer).unwrap_or(0);
            let cost = part.get("cost").and_then(Json::number);
            let unpriced = part.get("unpriced").and_then(Json::number).unwrap_or(0.0);
            total_tokens += tok;
            total_requests += req;
            if unpriced > 0.0 || (tok > 0.0 && cost.is_none()) {
                partial = true;
            }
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
        devices = dashboard.get("devices").and_then(Json::integer).map(|n| n + 1).unwrap_or(1);
    } else if let Some((dev_count, rows, any_error)) = runtime.today_widget_breakdown() {
        known = true;
        // Panel is viewing another range (7d/month) or a single remote computer: compute today's complete merged
        // summary + per-tool rows directly from today's verified calendar-day cache (`WID-5`, `WID-6`).
        devices = dev_count;
        partial = any_error;
        for (id, label, summary) in &rows {
            let tok = summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
            let req = summary.get("requests").and_then(Json::number).unwrap_or(0.0).round() as i64;
            let cost = summary_cost_value(summary).and_then(|v| v.python_float());
            let unpriced = summary.get("unpricedRequests").and_then(Json::number).unwrap_or(0.0);
            total_tokens += tok;
            total_requests += req;
            if unpriced > 0.0 || (tok > 0.0 && cost.is_none()) {
                partial = true;
            }
            if let Some(c) = cost {
                total_cost += c;
                has_cost = true;
            }
            if tok > 0.0 || req > 0 {
                tools_rows.push((
                    cost.unwrap_or(-1.0),
                    tok,
                    object! {
                        "id" => id.as_str(),
                        "name" => label.as_str(),
                        "costText" => format_money(cost, &unit),
                        "tokensText" => format_tokens(tok),
                        "requests" => req,
                    },
                ));
            }
        }
    }
    tools_rows.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
    tools_rows.truncate(6);

    let (balances, subscriptions) = extract_balances_and_subscriptions(entries);
    let lang = read_language(Path::new(&runtime.state_dir));
    let zone = runtime.local_zone();
    let today_day = crate::tally::local_day(now(), &zone);
    // When today ends in the counting zone: the widget judged today by the system's zone, which can differ
    // (OCX_TIMEZONE), so for hours of each day its title became a date and its time turned orange (UX-23).
    let day_ends =
        crate::range_usage::next_local_midnight(crate::range_usage::range_bounds("today", now(), &zone).0, &zone);

    object! {
        "schema" => 1,
        "updatedAt" => now(),
        "day" => today_day,
        "dayEnds" => day_ends,
        "lang" => lang,
        "today" => object! {
            "costText" => format_money(has_cost.then_some(total_cost), &unit),
            "costPartial" => partial && has_cost,
            "tokensText" => format_tokens(total_tokens),
            "requests" => total_requests,
            "devices" => devices,
            "pending" => !known,
        },
        "apiBalances" => Json::Array(balances),
        "subscriptions" => Json::Array(subscriptions),
        "tools" => Json::Array(tools_rows.into_iter().map(|(_, _, o)| Json::Object(o)).collect()),
    }
}

/// Atomically writes `widget-snapshot.json` into `<state_dir>` on macOS, refreshing `updatedAt` at least every
/// 15 minutes while Starmeter is alive so an idle-but-running App doesn't look stale in the widget (`WID-6`).
pub fn write_snapshot(runtime: &Runtime, dashboard: &Object, entries: &[Json]) {
    let mut payload = build_snapshot(runtime, dashboard, entries);
    let state_dir = Path::new(&runtime.state_dir);
    let target = snapshot_path(state_dir);
    let existing = std::fs::read(&target).ok().and_then(|d| Json::parse(&d).ok()).and_then(|v| v.as_object().cloned());

    // Hash without `updatedAt` so identical renders don't churn disk every few seconds.
    let mut comparable = payload.clone();
    comparable.remove("updatedAt");
    let content_hash = py::sha256_hex(Json::Object(comparable).serialized().as_bytes());
    payload.insert("hash", content_hash.as_str());

    let current_now = now();
    let prev_ts = existing.as_ref().and_then(|prev| prev.get("updatedAt")?.number()).unwrap_or(0.0);
    let unchanged = existing
        .as_ref()
        .and_then(|prev| prev.get("hash")?.as_str())
        .is_some_and(|prev_hash| prev_hash == content_hash)
        && current_now - prev_ts >= 0.0
        && current_now - prev_ts < 900.0;
    if unchanged {
        return;
    }

    let bytes = Json::Object(payload).serialized().into_bytes();
    let _ = files::make_directory(state_dir, 0o700);
    let _ = files::replace_atomically(&target, &bytes, ".widget-", || Ok(()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_writes_deduplicated_widget_snapshot_with_real_entries() {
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
            "rangeKey" => "today",
            "rangeLabel" => "今天",
            "currency" => object! { "symbol" => "$", "rate" => 1.0 },
            "providers" => vec![object! {
                "id" => "claude", "name" => "Claude", "available" => true,
                "tokens" => 15000, "requests" => 3, "cost" => 12.34,
            }],
        };
        // Real resource_panel_entries shape (`module`, `usageLevel`, `share`) — verifies WID-1 fix!
        let entries = vec![
            object! {
                "module" => "deepseek",
                "label" => "DeepSeek",
                "value" => "余额 ¥42.00",
                "usageLevel" => "normal",
            }
            .into(),
            object! {
                "module" => "claude-subscription",
                "label" => "Claude 订阅",
                "value" => "本周已用 36%",
                "usageLevel" => "normal",
                "share" => 0.36,
            }
            .into(),
            object! {
                "module" => "chatgpt-api",
                "label" => "ChatGPT API",
                "value" => "已配置",
            }
            .into(),
        ];
        write_snapshot(&rt, &dash, &entries);
        let path = snapshot_path(&state);
        assert!(path.is_file());
        let first = Json::parse(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(first.get("today").and_then(|t| t.get("tokensText")).and_then(Json::as_str), Some("15.0K"));
        assert_eq!(first.get("today").and_then(|t| t.get("costText")).and_then(Json::as_str), Some("$12.34"));
        // DeepSeek API balance included; ChatGPT API ("已配置") excluded; Claude plan included!
        let balances = first.get("apiBalances").and_then(Json::as_array).unwrap();
        assert_eq!(balances.len(), 1);
        assert_eq!(balances[0].get("id").and_then(Json::as_str), Some("deepseek"));
        assert_eq!(balances[0].get("value").and_then(Json::as_str), Some("余额 ¥42.00"));
        let subs = first.get("subscriptions").and_then(Json::as_array).unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].get("id").and_then(Json::as_str), Some("claude-subscription"));
        assert_eq!(subs[0].get("percent").and_then(Json::number), Some(36.0));

        // Second call with identical data must not rewrite disk (updatedAt unchanged).
        let ts1 = first.get("updatedAt").and_then(Json::number).unwrap();
        write_snapshot(&rt, &dash, &entries);
        let second = Json::parse(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(second.get("updatedAt").and_then(Json::number).unwrap(), ts1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
