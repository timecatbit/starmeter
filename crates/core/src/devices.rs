//! 多台电脑合并: every computer writes what Summary counts of each range into a folder the user picked on each of them
//! (iCloud Drive, Dropbox, OneDrive, Syncthing…), one file per computer, and adds the other computers' files to its
//! own figures. No server: the folder's own sync carries the files. A file holds tool and model names with counts by
//! day and by hour, never paths, projects, sessions, prompts or keys.
//!
//! The figures merged are what Summary counts on the computer that wrote them (a gateway's carried requests already
//! counted once there), added into this computer's records of the same tool by day, by hour and by model, so the
//! cards, Summary, the trend, the heatmap, the share picture and the export all take them in. A tool only the other
//! computer uses counts here once it is ticked here. A range's figures from another computer are used only while they
//! describe the same stretch of time (a day apart at most, for computers in other time zones) and the file is under
//! two days old.

use std::path::{Path, PathBuf};

use crate::dashboard::{Selected, summary_usage};
use crate::files;
use crate::json::{Json, Object};
use crate::object;
use crate::preferences::{MODULES, USAGE};
use crate::py;
use crate::runtime::{self, RANGES, Runtime, now};

/// The folder inside the one the user picked.
pub const FOLDER: &str = "starmeter-devices";
const SCHEMA: i64 = 1;
/// How often this computer's file is written.
const WRITE_EVERY: f64 = 600.0;
/// A file older than this is left out.
const STALE: f64 = 2.0 * 86400.0;
/// What a usage record keeps for another computer: its counts.
const KEPT: [&str; 5] = ["summary", "models", "days", "hours", "firstActivityAt"];

/// The calendar day a range starts on, in the zone the ranges are counted in (the computer's, or OCX_TIMEZONE): today's
/// or yesterday's date, the first day of 7 or 30 days, of the week or of the month. Two computers' ranges are the same
/// when their days are, whatever their time zones.
pub(crate) fn range_day(bundle: &Object, zone: &jiff::tz::TimeZone) -> Option<String> {
    let start = bundle.get("start").and_then(Json::number)?;
    Some(crate::tally::local_day(start, zone))
}

/// How far another computer's range may sit from this one's and still be the same range (a file from before the
/// range's day was written down: see range_day).
fn allowed_shift(key: &str) -> f64 {
    match key {
        "24h" => 7200.0,
        "all" => f64::INFINITY,
        _ => 86400.0,
    }
}

/// Adds b to a: whole numbers stay whole.
fn add_number(a: &Json, b: &Json) -> Option<Json> {
    match (a, b) {
        (Json::Int(x), Json::Int(y)) => {
            Some(x.checked_add(*y).map_or_else(|| Json::Double(*x as f64 + *y as f64), Json::Int))
        }
        (Json::Null, y) => y.number().is_some().then(|| y.clone()),
        (x, y) => match (x.number(), y.number()) {
            (Some(x), Some(y)) => Some(Json::Double(x + y)),
            _ => None,
        },
    }
}

/// Every number of `from` added into `into`; the coverage ratio is this computer's own and stays, and a join key
/// (such as `"timestamp"` on hourly rows) is never summed (`HUB-17`).
fn add_numbers(into: &mut Object, from: &Object, skip: Option<&str>) {
    for (name, value) in from.iter() {
        if name == "coverageRatio" || name == "timestamp" || skip == Some(name.as_str()) || value.as_bool().is_some() {
            continue;
        }
        if let Some(previous) = into.get_mut(name) {
            if let Some(sum) = add_number(previous, value) {
                *previous = sum;
            }
        } else if value.number().is_some() {
            into.insert(name.clone(), value.clone());
        }
    }
}

// Match Json equality: timestamp 10 joins 10.0, both signs of zero join, "10" is a distinct
// string. Non-scalar keys fall back to the original comparison.
#[derive(PartialEq, Eq, Hash)]
enum RowKey {
    Text(String),
    Number(u64),
}

fn row_key(value: &Json) -> Option<RowKey> {
    if let Json::String(s) = value {
        return Some(RowKey::Text(s.clone()));
    }
    let number = match value {
        Json::Bool(b) => f64::from(*b),
        _ => value.number()?,
    };
    if number.is_nan() {
        return None;
    }
    Some(RowKey::Number(if number == 0.0 { 0 } else { number.to_bits() }))
}

/// Rows (by day, by hour, by model) added in first-seen order. Index long lists once instead
/// of walking every accumulated hour again for each hour reported by the next device.
fn add_rows(into: &mut Vec<Json>, from: &[Json], field: &str) {
    let indexed = from.len() > 1 && into.len() + from.len() > 32;
    let mut positions = std::collections::HashMap::new();
    if indexed {
        for (i, row) in into.iter().enumerate() {
            if let Some(key) = row.get(field).and_then(row_key) {
                positions.entry(key).or_insert(i);
            }
        }
    }
    for row in from.iter().filter_map(Json::as_object) {
        let Some(name) = row.get(field) else { continue };
        let position = if indexed && let Some(key) = row_key(name) {
            *positions.entry(key).or_insert(into.len())
        } else {
            into.iter().position(|r| r.get(field) == Some(name)).unwrap_or(into.len())
        };
        if let Some(mine) = into.get_mut(position).and_then(Json::as_object_mut) {
            add_numbers(mine, row, Some(field));
        } else {
            into.push(Json::Object(row.clone()));
        }
    }
}

/// Another computer's counted record of a tool, added into this computer's record of it.
pub fn merge_usage(into: &mut Object, from: &Object) {
    if let Some(summary) = from.get("summary").and_then(Json::as_object) {
        if let Some(mine) = into.get_mut("summary").and_then(Json::as_object_mut) {
            add_numbers(mine, summary, None);
        } else {
            let mut mine = Object::new();
            add_numbers(&mut mine, summary, None);
            into.insert("summary", mine);
        }
    }
    for (list, field) in [("models", "model"), ("days", "date"), ("hours", "timestamp")] {
        if let Some(rows) = from.get(list).and_then(Json::as_array) {
            if let Some(Json::Array(mine)) = into.get_mut(list) {
                add_rows(mine, rows, field);
            } else {
                let mut mine = Vec::with_capacity(rows.len());
                add_rows(&mut mine, rows, field);
                into.insert(list, Json::Array(mine));
            }
        }
    }
    if let Some(first) = from.get("firstActivityAt").and_then(Json::number) {
        let earlier = into.get("firstActivityAt").and_then(Json::number).is_none_or(|mine| first < mine);
        if earlier {
            into.insert("firstActivityAt", Json::from(first));
        }
    }
}

/// Another computer's counted record of a source added into this computer's whole record of it. When this computer's
/// own read failed, the others' figures still count and the card says what is missing (本机记录未读取), rather than the
/// error hiding them; a record a gateway partly counted keeps its counted part too, the other computer's all counted.
fn add_source(mine: &mut Object, theirs: &Object) {
    if mine.get("error").is_some_and(Json::is_truthy) {
        let reason = mine.remove("error").unwrap_or(Json::Null);
        for stale in ["summary", "models", "days", "hours", "counted"] {
            mine.remove(stale);
        }
        mine.insert("localError", reason);
    }
    merge_usage(mine, theirs);
    if let Some(counted) = mine.get_mut("counted").and_then(Json::as_object_mut) {
        merge_usage(counted, theirs);
    }
    // The other computers' part on its own: already counted once there, it counts here whatever this computer's
    // gateways decide about its own records.
    if let Some(others) = mine.get_mut("others").and_then(Json::as_object_mut) {
        merge_usage(others, theirs);
    } else {
        let mut others = Object::new();
        merge_usage(&mut others, theirs);
        mine.insert("others", others);
    }
}

/// What another computer's file says of one range, when it is the same range as this computer's: the same calendar day
/// for the ranges counted by day (yesterday's today from a computer switched off at midnight is not today), the same
/// hours give or take two for the last 24, any for everything.
fn usable(entry: &Object, key: &str, start: f64, day: Option<&str>, written: f64, now: f64) -> bool {
    if now - written > STALE || written - now > 600.0 {
        return false;
    }
    if key == "all" {
        return true;
    }
    let theirs = entry.get("start").and_then(Json::number).unwrap_or(f64::NAN);
    if key == "24h" {
        return (theirs - start).abs() <= allowed_shift(key);
    }
    match (entry.get("day").and_then(Json::as_str), day) {
        (Some(theirs), Some(mine)) => theirs == mine,
        // A file from before the day was written down: within a day of this range's start, and this range's record
        // read since it began (a file written again after midnight can still hold yesterday's today).
        _ => {
            let read = entry.get("end").and_then(Json::number).unwrap_or(written);
            (theirs - start).abs() <= allowed_shift(key) && read >= start
        }
    }
}

/// The day before a "YYYY-MM-DD" day.
fn previous_day(day: &str) -> Option<String> {
    day.parse::<jiff::civil::Date>().ok()?.yesterday().ok().map(|date| date.to_string())
}

/// A range's record without its first day: that day's row comes off each source's summary, days and hours (before
/// `cut`). Its models aren't kept by day (see take_off). None when a source that was used keeps no days, so its first
/// day can't come off and would be counted twice.
fn without_first_day(entry: &Object, first: &str, cut: f64) -> Option<Object> {
    let mut entry = entry.clone();
    let Some(sources) = entry.get("sources").and_then(Json::as_object).cloned() else { return Some(entry) };
    let mut trimmed = Object::new();
    for (source, usage) in sources.iter() {
        let Some(usage) = usage.as_object() else {
            trimmed.insert(source.clone(), usage.clone());
            continue;
        };
        let mut usage = usage.clone();
        let days = usage.get("days").and_then(Json::as_array).cloned().unwrap_or_default();
        if was_used(&usage) && days.is_empty() {
            return None;
        }
        let (gone, kept): (Vec<Json>, Vec<Json>) =
            days.into_iter().partition(|row| row.get("date").and_then(Json::as_str) == Some(first));
        take_off(&mut usage, &gone);
        usage.insert("days", Json::Array(kept));
        if let Some(hours) = usage.get("hours").and_then(Json::as_array) {
            let kept: Vec<Json> = hours
                .iter()
                .filter(|row| row.get("timestamp").and_then(Json::number).is_none_or(|at| at >= cut))
                .cloned()
                .collect();
            usage.insert("hours", Json::Array(kept));
        }
        trimmed.insert(source.clone(), Json::Object(usage));
    }
    entry.insert("sources", Json::Object(trimmed));
    Some(entry)
}

/// Whether a source's record of a range counts any use.
fn was_used(usage: &Object) -> bool {
    usage.get("summary").is_some_and(|summary| {
        ["requests", "totalTokens"]
            .iter()
            .any(|field| summary.get(field).and_then(Json::number).is_some_and(|count| count > 0.0))
    })
}

/// Each row's counts off a source's summary (its date, hour, coverage and sessions aren't counts).
fn take_off(usage: &mut Object, rows: &[Json]) {
    if rows.is_empty() {
        return;
    }
    let Some(mut summary) = usage.get("summary").and_then(Json::as_object).cloned() else { return };
    let before = summary.clone();
    for row in rows.iter().filter_map(Json::as_object) {
        for (field, value) in row.iter() {
            if matches!(field.as_str(), "date" | "timestamp" | "coverageRatio" | "sessions") {
                continue;
            }
            let left = match (summary.get(field), value) {
                (Some(Json::Int(total)), Json::Int(less)) => Json::Int(total - less),
                (Some(total), less) => match (total.number(), less.number()) {
                    (Some(total), Some(less)) => Json::Double(total - less),
                    _ => continue,
                },
                _ => continue,
            };
            summary.insert(field.clone(), left);
        }
    }
    // Device files keep totals by model, but not by model and hour or day. What came off the tool comes off each model
    // in proportion, so the models keep their names and add up to the tool again (用户：按比例扣减); each model's own
    // figures for the shorter window are an estimate. This adjusts the view only; the device file stays intact.
    if summary != before
        && let Some(models) = usage.get("models").and_then(Json::as_array).filter(|m| !m.is_empty())
    {
        let models = scale_models(models, &before, &summary);
        usage.insert("models", Json::Array(models));
    }
    usage.insert("summary", Json::Object(summary));
}

/// Each model's counts scaled by how much of the tool's same count is left: a count in whole numbers shared out so the
/// models still add up to the tool's, the largest remainders rounding up. Rows left with nothing at all are dropped.
fn scale_models(models: &[Json], before: &Object, after: &Object) -> Vec<Json> {
    let ratio_of = |field: &str| {
        let was = before.get(field).and_then(Json::number)?;
        let left = after.get(field).and_then(Json::number)?;
        (was > 0.0).then(|| (left / was).clamp(0.0, 1.0))
    };
    let tokens = ratio_of("totalTokens").unwrap_or(1.0);
    let mut rows: Vec<Object> = models.iter().filter_map(Json::as_object).cloned().collect();
    let fields: Vec<String> = {
        let mut seen = Vec::new();
        for row in &rows {
            for (field, value) in row.iter() {
                if value.number().is_some() && !seen.contains(field) {
                    seen.push(field.clone());
                }
            }
        }
        seen
    };
    for field in &fields {
        let ratio = ratio_of(field).unwrap_or(tokens);
        let values: Vec<Option<Json>> = rows.iter().map(|row| row.get(field).cloned()).collect();
        if values.iter().flatten().all(|value| matches!(value, Json::Int(_))) {
            let scaled: Vec<f64> =
                values.iter().map(|value| value.as_ref().and_then(Json::number).unwrap_or(0.0) * ratio).collect();
            let mut shares: Vec<i64> = scaled.iter().map(|share| share.floor() as i64).collect();
            let mut short = scaled.iter().sum::<f64>().round() as i64 - shares.iter().sum::<i64>();
            let mut order: Vec<usize> = (0..scaled.len()).filter(|i| values[*i].is_some()).collect();
            order.sort_by(|a, b| (scaled[*b] - scaled[*b].floor()).total_cmp(&(scaled[*a] - scaled[*a].floor())));
            for i in order {
                if short <= 0 {
                    break;
                }
                shares[i] += 1;
                short -= 1;
            }
            for (row, (value, share)) in rows.iter_mut().zip(values.iter().zip(shares)) {
                if value.is_some() {
                    row.insert(field.clone(), Json::Int(share));
                }
            }
        } else {
            for row in &mut rows {
                if let Some(value) = row.get(field).and_then(Json::number) {
                    row.insert(field.clone(), Json::Double(value * ratio));
                }
            }
        }
    }
    rows.into_iter()
        .filter(|row| fields.iter().any(|field| row.get(field).and_then(Json::number).is_some_and(|n| n != 0.0)))
        .map(Json::Object)
        .collect()
}

/// A last-24-hours record without its hours before `cut`: their rows come off each source's summary. Its models aren't
/// kept by hour (see take_off). Only fresh reports may include sources without an hourly breakdown.
fn without_hours_before(entry: &Object, cut: f64, require_hours: bool) -> Option<Object> {
    let mut entry = entry.clone();
    let Some(sources) = entry.get("sources").and_then(Json::as_object).cloned() else { return Some(entry) };
    let mut trimmed = Object::new();
    for (source, usage) in sources.iter() {
        let Some(usage) = usage.as_object() else {
            trimmed.insert(source.clone(), usage.clone());
            continue;
        };
        let mut usage = usage.clone();
        let hours = usage.get("hours").and_then(Json::as_array).cloned().unwrap_or_default();
        if require_hours && was_used(&usage) && hours.is_empty() {
            return None;
        }
        let (gone, kept): (Vec<Json>, Vec<Json>) = hours
            .into_iter()
            .partition(|row| row.get("timestamp").and_then(Json::number).is_some_and(|at| at + 3600.0 <= cut));
        if !gone.is_empty() {
            take_off(&mut usage, &gone);
            usage.insert("hours", Json::Array(kept));
        }
        trimmed.insert(source.clone(), Json::Object(usage));
    }
    entry.insert("sources", Json::Object(trimmed));
    Some(entry)
}

/// Even a recent report may have crossed a whole-hour boundary since it was written.
/// Keep sources without an hourly breakdown during the existing two-hour grace period.
pub fn fresh_range_entry(entry: &Object, key: &str, start: f64) -> Object {
    if key == "24h"
        && let Some(theirs) = entry.get("start").and_then(Json::number)
        && (theirs / 3600.0).floor() < (start / 3600.0).floor()
        && let Some(trimmed) = without_hours_before(entry, start, false)
    {
        return trimmed;
    }
    entry.clone()
}

/// Another computer's last 24 hours written a while ago (asleep since, or not yet synced again): the hours from before
/// this computer's last 24 come off and the rest counts, as its today still does. It was left out once it was two
/// hours old (UX-9).
fn last_day_behind(ranges: &Object, start: f64) -> Option<Object> {
    let entry = ranges.get("24h").and_then(Json::as_object)?;
    let theirs = entry.get("start").and_then(Json::number).filter(|theirs| theirs.is_finite() && *theirs > 0.0)?;
    if theirs < start && start - theirs < 86_400.0 { without_hours_before(entry, start, true) } else { None }
}

/// Another computer's record of a range when its days are one behind this computer's: asleep since before midnight,
/// or in a time zone that hasn't reached it yet. Its today is this computer's yesterday; its last 7 or 30 days start a
/// day earlier and lose that first day. Without this a laptop closed overnight was left out of 昨天, 近 7 天 and
/// 近 30 天 until it woke (UX-1).
fn behind_entry(ranges: &Object, key: &str, start: f64, day: Option<&str>, written: f64, now: f64) -> Option<Object> {
    if now - written > STALE || written - now > 600.0 {
        return None;
    }
    if key == "24h" {
        return last_day_behind(ranges, start);
    }
    let mine = day?;
    match key {
        "yesterday" => ranges
            .get("today")
            .and_then(Json::as_object)
            .filter(|entry| entry.get("day").and_then(Json::as_str) == Some(mine))
            .cloned(),
        "7d" | "30d" => {
            let entry = ranges.get(key).and_then(Json::as_object)?;
            let first = entry.get("day").and_then(Json::as_str)?;
            if previous_day(mine).as_deref() == Some(first) { without_first_day(entry, first, start) } else { None }
        }
        _ => None,
    }
}

/// The record of a range to count from another computer's file: its own when it is the same range as this computer's,
/// else one a day behind (see behind_entry).
fn entry_for(device: &Object, key: &str, start: f64, day: Option<&str>, written: f64, now: f64) -> Option<Object> {
    let ranges = device.get("ranges").and_then(Json::as_object)?;
    match ranges.get(key).and_then(Json::as_object) {
        Some(entry) if usable(entry, key, start, day, written, now) => Some(fresh_range_entry(entry, key, start)),
        _ => behind_entry(ranges, key, start, day, written, now),
    }
}

/// The same for the Hub, which counts each computer by its own days: a computer's today whose day ended less than a
/// day ago is its yesterday, and its 7 or 30 days a day old lose their first day (UX-1).
pub fn behind_entry_by_window(ranges: &Object, key: &str, written: f64, now: f64) -> Option<Object> {
    if now - written > STALE || written - now > 600.0 {
        return None;
    }
    if key == "24h" {
        return last_day_behind(ranges, now - 86_400.0);
    }
    let source = match key {
        "yesterday" => "today",
        "7d" | "30d" => key,
        _ => return None,
    };
    let entry = ranges.get(source).and_then(Json::as_object)?;
    let start = entry.get("start").and_then(Json::number).filter(|start| start.is_finite() && *start > 0.0)?;
    let (_, until) = range_window_bounds(entry, source, start);
    if now < until || now >= until + 90_000.0 {
        return None;
    }
    if key == "yesterday" {
        return Some(entry.clone());
    }
    let first = entry.get("day").and_then(Json::as_str)?;
    without_first_day(entry, first, start + 86_400.0)
}

/// Strict device ID validation shared across Hub, WebDAV, and local mirrors (`DAV-1`, `HUB-9`).
pub fn is_safe_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && !id.contains("..")
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Strict device JSON filename validation for WebDAV / mirror directories (`DAV-1`): rejects path traversal,
/// Windows drive letters (`:`), slashes, and leading dots.
pub fn is_safe_device_filename(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else { return false };
    !stem.is_empty()
        && stem.len() <= 96
        && !stem.starts_with('.')
        && !stem.contains("..")
        && stem.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ' ' | '(' | ')' | '-'))
}

/// Computes the exact local-midnight validity window `[valid_from, valid_until)` for any calendar range key
/// starting at `start` in `zone` (`HUB-LIVE-DAY-1`, `HUB-CALENDAR-RANGES-1`):
/// - `today`: `[d0, d0 + 1d)`
/// - `yesterday`: `[d0 + 1d, d0 + 2d)`
/// - `7d`: `[d0 + 6d, d0 + 7d)`
/// - `30d`: `[d0 + 29d, d0 + 30d)`
/// - `week`: `[d0, d0 + 7d)`
/// - `month`: `[d0, first of next month)`
pub fn calendar_range_validity_in_zone(key: &str, start: f64, zone: &jiff::tz::TimeZone) -> (f64, f64) {
    let wall = crate::range_usage::Wall::at(start + 43_200.0, zone);
    let d0 = crate::range_usage::Wall::date(wall.year, wall.month, wall.day, zone);
    match key {
        "today" => (d0.timestamp(), d0.adding_days(1).timestamp()),
        "yesterday" => (d0.adding_days(1).timestamp(), d0.adding_days(2).timestamp()),
        "7d" => (d0.adding_days(6).timestamp(), d0.adding_days(7).timestamp()),
        "30d" => (d0.adding_days(29).timestamp(), d0.adding_days(30).timestamp()),
        "week" => (d0.timestamp(), d0.adding_days(7).timestamp()),
        "month" => {
            let (ny, nm) = if d0.month == 12 { (d0.year + 1, 1) } else { (d0.year, d0.month + 1) };
            (d0.timestamp(), crate::range_usage::Wall::date(ny, nm, 1, zone).timestamp())
        }
        _ => (d0.timestamp(), d0.adding_days(1).timestamp()),
    }
}

/// Resolves the exact validity window `[valid_from, valid_until)` for any calendar range entry (`HUB-CALENDAR-RANGES-1`):
/// 1. Explicit `validFrom`/`validUntil` (or `dayEnd` for `today`) reported by the device.
/// 2. Explicit `tz` / `timezone` IANA zone reported by the device -> exact local midnights in that zone.
/// 3. If `start` is an exact midnight in `TimeZone::system()` -> exact local midnights in system timezone.
/// 4. Fallback for older cross-timezone clients without `validUntil`/`tz` -> fixed 86,400s day multiples.
pub fn range_window_bounds(entry: &Object, key: &str, start: f64) -> (f64, f64) {
    if let (Some(vf), Some(vu)) =
        (entry.get("validFrom").and_then(Json::number), entry.get("validUntil").and_then(Json::number))
        && vf.is_finite()
        && vu.is_finite()
        && vf > 0.0
        && vu > vf + 18.0 * 3600.0
        && vu <= vf + 35.0 * 86400.0
    {
        return (vf, vu);
    }
    if key == "today"
        && let Some(end) = entry.get("dayEnd").and_then(Json::number)
        && end.is_finite()
        && end > start + 18.0 * 3600.0
        && end <= start + 30.0 * 3600.0
    {
        return (start, end);
    }
    if let Some(tz_name) = entry.get("tz").or_else(|| entry.get("timezone")).and_then(Json::as_str)
        && let Ok(zone) = jiff::tz::TimeZone::get(tz_name.trim())
    {
        return calendar_range_validity_in_zone(key, start, &zone);
    }
    let sys_zone = jiff::tz::TimeZone::system();
    let wall = crate::range_usage::Wall::at(start + 43_200.0, &sys_zone);
    let sys_midnight = crate::range_usage::Wall::date(wall.year, wall.month, wall.day, &sys_zone).timestamp();
    if (sys_midnight - start).abs() <= 1.0 {
        return calendar_range_validity_in_zone(key, start, &sys_zone);
    }
    match key {
        "today" => (start, start + 86400.0),
        "yesterday" => (start + 86400.0, start + 2.0 * 86400.0),
        "7d" => (start + 6.0 * 86400.0, start + 7.0 * 86400.0),
        "30d" => (start + 29.0 * 86400.0, start + 30.0 * 86400.0),
        "week" => (start, start + 7.0 * 86400.0),
        "month" => {
            let days_in_month = entry
                .get("day")
                .and_then(Json::as_str)
                .and_then(|d| d.parse::<jiff::civil::Date>().ok())
                .map(|d| f64::from(d.days_in_month()))
                .unwrap_or(31.0);
            (start, start + days_in_month * 86400.0)
        }
        _ => (start, start + 86400.0),
    }
}

/// Resolves the exact local-midnight end timestamp for a `"today"` range starting at `start` (`HUB-LIVE-DAY-1`).
pub fn today_window_end(entry: &Object, start: f64) -> f64 {
    range_window_bounds(entry, "today", start).1
}

/// Range freshness check for Hub aggregation (`HUB-6`, `HUB-12`, `HUB-13`, `HUB-LIVE-DAY-1`, `HUB-CALENDAR-RANGES-1`).
///
/// Uses Hub's own receipt timestamp (`written`) for staleness and validates calendar-day ranges against the
/// reporting computer's own `[validFrom, validUntil)` local window when `start` is present, covering `today`,
/// `yesterday`, `7d`, `30d`, `week`, and `month` across all timezones and 23h/23.5h/24h/24.5h/25h DST days.
pub fn range_is_fresh(entry: &Object, key: &str, written: f64, now_ts: f64) -> bool {
    if now_ts - written > STALE || written - now_ts > 600.0 {
        return false;
    }
    if key == "all" {
        return true;
    }
    if let Some(theirs) = entry.get("start").and_then(Json::number)
        && theirs.is_finite()
        && theirs > 0.0
    {
        if key == "24h" {
            return (theirs - (now_ts - 86400.0)).abs() <= allowed_shift("24h");
        }
        let (valid_from, valid_until) = range_window_bounds(entry, key, theirs);
        return now_ts >= valid_from - 600.0 && now_ts < valid_until;
    }
    let zone = jiff::tz::TimeZone::system();
    let (start, _) = crate::range_usage::range_bounds(key, now_ts, &zone);
    let day = (key != "all" && key != "24h").then(|| crate::tally::local_day(start, &zone));
    usable(entry, key, start, day.as_deref(), written, now_ts)
}

impl Runtime {
    /// Where this computer's file and the others' are, once a folder is picked and still there.
    pub fn devices_root(&self) -> Option<PathBuf> {
        let chosen = self.settings().get("syncFolder").and_then(Json::as_str).map(String::from).unwrap_or_default();
        if chosen.is_empty() || !Path::new(&chosen).is_dir() {
            return None;
        }
        Some(Path::new(&chosen).join(FOLDER))
    }

    /// This computer's lasting name in the folder: made once, kept in the settings folder.
    /// Synchronized across threads and processes (`R14-11`) so simultaneous first launches agree on one ID.
    pub fn device_id(&self) -> String {
        let state = Path::new(&self.state_dir);
        let path = state.join("device-id");
        let read_existing = || {
            std::fs::read_to_string(&path).ok().and_then(|text| {
                let text = text.trim();
                (text.len() == 16 && text.chars().all(|c| c.is_ascii_hexdigit())).then(|| text.to_string())
            })
        };
        if let Some(existing) = read_existing() {
            return existing;
        }
        static IN_PROCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _mem = IN_PROCESS.lock().unwrap_or_else(|e| e.into_inner());
        let _ = files::make_directory(state, 0o700);
        let _file_lock = crate::platform::lock(&state.join("device-id.lock"), true);
        if let Some(existing) = read_existing() {
            return existing;
        }
        let seed = format!(
            "{}|{}|{}|{:?}",
            self.state_dir,
            std::process::id(),
            now(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
        );
        let id = py::sha256_hex(seed.as_bytes())[..16].to_string();
        let _ = files::replace_atomically(&path, id.as_bytes(), ".device-", || Ok(()));
        id
    }

    /// The name the other computers show for this one: the user's, else the computer's own (cached per process so
    /// snapshots don't spawn `scutil` repeatedly, `DEV-4`).
    pub fn device_name(&self) -> String {
        let chosen = self.settings().get("deviceName").and_then(Json::as_str).unwrap_or("").trim().to_string();
        if !chosen.is_empty() {
            return chosen;
        }
        if let Some(name) = self.env("COMPUTERNAME") {
            return name.to_string();
        }
        static HOST_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        HOST_NAME
            .get_or_init(|| {
                #[cfg(target_os = "macos")]
                if let Some(name) = crate::shell::run(&["/usr/sbin/scutil", "--get", "ComputerName"], 3.0, None, None) {
                    let name = name.trim();
                    if !name.is_empty() {
                        return name.to_string();
                    }
                }
                crate::shell::run(&["hostname"], 3.0, None, None)
                    .map(|name| name.trim().trim_end_matches(".local").to_string())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "这台电脑".into())
            })
            .clone()
    }

    /// Whether built-in WebDAV multi-device sync is configured (memoized per render; `DAV-4`).
    pub fn webdav_configured(&self) -> bool {
        self.memoized("webdav_configured", || crate::webdav::load_config(Path::new(&self.state_dir)).is_some())
    }

    /// Whether self-hosted Starmeter Hub sync is configured (memoized per render; `DAV-4`).
    pub fn hub_configured(&self) -> bool {
        self.memoized("hub_configured", || crate::hub_sync::load_config(Path::new(&self.state_dir)).is_some())
    }

    /// Whether any multi-device sync transport (synced folder, WebDAV, or Hub) is active.
    pub fn devices_sync_enabled(&self) -> bool {
        self.devices_root().is_some() || self.webdav_configured() || self.hub_configured()
    }

    /// Builds this computer's sanitized device usage payload (shared by Folder, WebDAV, and Hub).
    pub fn build_device_payload(&self) -> Object {
        let id = self.device_id();
        let now = now();
        let mut ranges = Object::new();
        let zone = self.local_zone();
        for (key, _) in RANGES {
            let record = self.read_cache(&self.range_cache_name(Some(key)));
            let Some(bundle) = record.get("payload").and_then(Json::as_object) else { continue };
            if bundle.get("range") != Some(&Json::from(key)) {
                continue;
            }
            let selected: Vec<Selected> = MODULES
                .iter()
                .filter(|module| USAGE.contains(&module.key) && self.module_enabled(module.key))
                .map(|module| {
                    (
                        module.key.to_string(),
                        module.label.clone(),
                        bundle.get(module.key).and_then(Json::as_object).cloned().unwrap_or_default(),
                    )
                })
                .collect();
            let counted = summary_usage(&selected);
            let mut sources = Object::new();
            for (source, _, usage) in &selected {
                if usage.get("error").is_some_and(Json::is_truthy) {
                    continue;
                }
                let Some(part) = counted.get(source).and_then(|part| part.get("usage")).and_then(Json::as_object)
                else {
                    continue;
                };
                if !was_used(part) {
                    continue;
                }
                let kept: Object = KEPT
                    .iter()
                    .filter_map(|name| part.get(name).map(|value| ((*name).to_string(), value.clone())))
                    .collect();
                sources.insert(source.clone(), Json::Object(kept));
            }
            let mut entry = object! {
                "start" => bundle.get("start").cloned().unwrap_or(Json::Null),
                "end" => bundle.get("end").cloned().unwrap_or(Json::Null),
                "day" => range_day(bundle, &zone).map_or(Json::Null, Json::from),
                "sources" => sources,
            };
            if matches!(key, "today" | "yesterday" | "7d" | "30d" | "week" | "month")
                && let Some(start) = bundle.get("start").and_then(Json::number).filter(|s| s.is_finite() && *s > 0.0)
            {
                let (valid_from, valid_until) = calendar_range_validity_in_zone(key, start, &zone);
                entry.insert("validFrom", valid_from);
                entry.insert("validUntil", valid_until);
                if key == "today" {
                    entry.insert("dayEnd", valid_until);
                }
                if let Some(tz) = zone.iana_name() {
                    entry.insert("tz", tz);
                }
            }
            ranges.insert(key, entry);
        }
        object! {
            "schema" => SCHEMA, "device" => id.as_str(), "name" => self.device_name(), "version" => runtime::VERSION,
            "updatedAt" => now, "ranges" => ranges,
        }
    }

    /// Publishes this computer's device snapshot to the local sync folder, WebDAV, and/or Hub (`force` bypasses
    /// interval throttle). Avoids building the 8-range payload when every transport is throttled (`DAV-4`).
    pub fn publish_device(&self, force: bool) -> bool {
        let mut published = false;
        let mut payload_cache: Option<Object> = None;
        let mut serialized: Option<Vec<u8>> = None;
        let cache_root = Path::new(&self.cache_dir);

        if let Some(root) = self.devices_root() {
            let id = self.device_id();
            let path = root.join(format!("{id}.json"));
            let now = now();
            let due = force
                || !read_object(&path)
                    .and_then(|file| file.get("updatedAt").and_then(Json::number))
                    .is_some_and(|written| now - written < WRITE_EVERY && written <= now);
            if due && files::make_directory(&root, 0o700).is_ok() {
                let obj = payload_cache.get_or_insert_with(|| self.build_device_payload());
                let bytes = serialized.get_or_insert_with(|| Json::Object(obj.clone()).serialized().into_bytes());
                if files::replace_atomically(&path, bytes, ".device-", || Ok(())).is_ok() {
                    published = true;
                }
            }
        }

        if self.webdav_configured() && crate::webdav::is_due(cache_root, force) {
            let obj = payload_cache.get_or_insert_with(|| self.build_device_payload());
            let bytes = serialized.get_or_insert_with(|| Json::Object(obj.clone()).serialized().into_bytes());
            if crate::webdav::sync_now(self, bytes, force).is_ok() {
                published = true;
            }
        }

        if self.hub_configured()
            && !self.mac_app
            && !self.is_desktop()
            && !crate::hub_sync::primary_lease_active(Path::new(&self.state_dir), now())
        {
            let mut reporter = crate::hub_reporter::Reporter::default();
            // The heartbeat notes its own outcome, for the Hub it went to (R17-01).
            if let Ok(reply) = reporter.beat(self, 60, true, true) {
                published |= crate::hub_sync::sync_report(self, force || reply.send_usage).is_ok();
            }
        }
        published
    }

    /// The other computers' files across all configured sync roots (local folder + WebDAV + Hub cache mirrors),
    /// newest first, deduplicated by device id; this computer's own is always excluded (memoized per render; `DEV-4`).
    pub fn other_devices(&self) -> Vec<Object> {
        self.memoized("other_devices", || {
            let mut roots: Vec<PathBuf> = Vec::new();
            if let Some(root) = self.devices_root() {
                roots.push(root);
            }
            if self.webdav_configured() {
                let mirror = crate::webdav::cache_dir(Path::new(&self.cache_dir));
                if mirror.is_dir() {
                    roots.push(mirror);
                }
            }
            if self.hub_configured() {
                let mirror = crate::hub_sync::cache_dir(Path::new(&self.cache_dir));
                if mirror.is_dir() {
                    roots.push(mirror);
                }
            }
            if roots.is_empty() {
                return vec![];
            }
            let id = self.device_id();
            let mine = format!("{id}.json");
            let mut found: Vec<Object> = Vec::new();
            for root in roots {
                if let Ok(entries) = std::fs::read_dir(&root) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if !(name.ends_with(".json") && !name.starts_with('.') && name != mine) {
                            continue;
                        }
                        if let Some(file) = read_object(&entry.path())
                            && file.get("schema") == Some(&Json::Int(SCHEMA))
                            && file.get("ranges").and_then(Json::as_object).is_some()
                            && file.get("updatedAt").and_then(Json::number).is_some()
                        {
                            found.push(file);
                        }
                    }
                }
            }
            found.sort_by(|a, b| {
                let at = |file: &Object| file.get("updatedAt").and_then(Json::number).unwrap_or(0.0);
                at(b).total_cmp(&at(a))
            });
            let mut seen = std::collections::HashSet::new();
            found.retain(|file| match file.get("device").and_then(Json::as_str) {
                Some(device) => device != id && seen.insert(device.to_string()),
                None => true,
            });
            found
        })
    }

    /// Other computers whose synced snapshot is still within the 2-day freshness window (`DEV-3`, `DEV-5`, `DEV-6`).
    pub fn fresh_other_devices(&self) -> Vec<Object> {
        let current_now = now();
        self.other_devices()
            .into_iter()
            .filter(|device| {
                let written = device.get("updatedAt").and_then(Json::number).unwrap_or(0.0);
                current_now - written <= STALE && written - current_now <= 600.0
            })
            .collect()
    }

    /// Which device view is currently active: `"all"` (merged), `"local"`, or a remote device id.
    pub fn selected_device(&self) -> String {
        if let Some(over) = &self.device_scope_override {
            let trimmed = over.trim();
            return if trimmed.is_empty() { "all".into() } else { trimmed.into() };
        }
        let settings = self.settings();
        let scope = settings.get("deviceScope").and_then(Json::as_str).unwrap_or("all").trim();
        if scope.is_empty() { "all".into() } else { scope.into() }
    }

    /// A cached range record with the other computers' figures applied according to the saved `deviceScope`.
    pub fn with_devices(&self, key: &str, record: Object) -> Object {
        let scope = self.selected_device();
        self.with_devices_scope(key, record, &scope)
    }

    /// A cached range record with multi-device selection applied for an explicit `scope` (`"all"`, `"local"`,
    /// or a remote device id / name). Single-machine setups return `record` untouched.
    pub fn with_devices_scope(&self, key: &str, mut record: Object, scope: &str) -> Object {
        let devices = self.other_devices();
        if devices.is_empty() {
            return record;
        }
        let Some(mut bundle) = record.get("payload").and_then(Json::as_object).cloned() else { return record };
        if bundle.get("range") != Some(&Json::from(key)) {
            return record;
        }
        let start = bundle.get("start").and_then(Json::number).unwrap_or(0.0);
        let day = range_day(&bundle, &self.local_zone());
        let now = now();
        let wanted = scope.trim();
        let my_id = self.device_id();
        let my_name = self.device_name();

        // As in the CLI, reserved scopes and exact IDs take precedence over display names.
        if !wanted.is_empty() && !wanted.eq_ignore_ascii_case("all") {
            // Ignore expired devices so a stale selection falls back to "all" (DEV-5).
            let mut fresh = devices.iter().filter(|device| {
                let written = device.get("updatedAt").and_then(Json::number).unwrap_or(0.0);
                now - written <= STALE && written - now <= 600.0
            });
            let by_id = fresh.clone().find(|device| device.get("device").and_then(Json::as_str) == Some(wanted));
            if wanted.eq_ignore_ascii_case("local")
                || wanted == my_id
                || (by_id.is_none() && wanted.eq_ignore_ascii_case(&my_name))
            {
                bundle.insert("deviceScope", "local");
                bundle.insert("deviceName", my_name);
                record.insert("payload", Json::Object(bundle));
                return record;
            }
            let found = by_id.or_else(|| {
                fresh.find(|device| {
                    device.get("name").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(wanted))
                })
            });
            if let Some(device) = found {
                let dev_id = device.get("device").and_then(Json::as_str).unwrap_or(wanted).to_string();
                let dev_name = device.get("name").and_then(Json::as_str).unwrap_or(&dev_id).to_string();
                let written = device.get("updatedAt").and_then(Json::number).unwrap_or(0.0);
                // Replace local source payloads with this remote device's own payloads for the range.
                for source in USAGE {
                    bundle.remove(source);
                }
                bundle.remove("devices");
                let usable_entry = entry_for(device, key, start, day.as_deref(), written, now);
                if let Some(entry) = usable_entry.as_ref() {
                    for (source, usage) in
                        entry.get("sources").and_then(Json::as_object).into_iter().flat_map(Object::iter)
                    {
                        if USAGE.contains(&source.as_str())
                            && let Some(theirs) = usage.as_object()
                        {
                            // Already deduplicated on the remote computer: attach `others` so local gateway rules
                            // never exclude this remote machine's direct ChatGPT/Claude usage from Summary (`DEV-1`).
                            let mut remote_usage = theirs.clone();
                            remote_usage.insert("others", Json::Object(theirs.clone()));
                            bundle.insert(source.clone(), Json::Object(remote_usage));
                        }
                    }
                }
                for source in USAGE {
                    // Never synthesize zero-value gateway placeholders (`opencodex`, `magpie`) when the remote
                    // machine did not report them — otherwise `summary_usage` defers ChatGPT to the empty gateway (`DEV-1`).
                    if matches!(source, "opencodex" | "magpie") {
                        continue;
                    }
                    if self.module_enabled(source) && !bundle.contains_key(source) {
                        bundle.insert(
                            source,
                            object! {
                                "summary" => object! {
                                    "totalTokens" => 0, "requests" => 0, "estimatedCostUsd" => 0.0, "coverageRatio" => 1.0,
                                },
                                "models" => Json::Array(vec![]),
                                "days" => Json::Array(vec![]),
                                "hours" => Json::Array(vec![]),
                            },
                        );
                    }
                }
                bundle.insert("deviceScope", dev_id);
                bundle.insert("deviceName", dev_name);
                bundle.insert("deviceUpdatedAt", written);
                // Show the remote computer's sync time as "更新时间" when inspecting it alone (`DEV-4`).
                if written > 0.0 {
                    record.insert("fetchedAt", Json::from(written));
                }
                record.insert("payload", Json::Object(bundle));
                return record;
            }
        }

        // Default `"all"` merged view across this computer + every usable remote device.
        let mut merged = 0;
        for device in &devices {
            let written = device.get("updatedAt").and_then(Json::number).unwrap_or(0.0);
            let Some(entry) = entry_for(device, key, start, day.as_deref(), written, now) else {
                continue;
            };
            merged += 1;
            for (source, usage) in entry.get("sources").and_then(Json::as_object).into_iter().flat_map(Object::iter) {
                let Some(theirs) = usage.as_object() else { continue };
                if !USAGE.contains(&source.as_str()) {
                    continue;
                }
                let mut mine = bundle.get(source).and_then(Json::as_object).cloned().unwrap_or_default();
                add_source(&mut mine, theirs);
                bundle.insert(source.clone(), Json::Object(mine));
            }
        }
        bundle.insert("deviceScope", "all");
        if merged > 0 {
            bundle.insert("devices", Json::Int(merged));
        }
        record.insert("payload", Json::Object(bundle));
        record
    }

    /// Per-device summary rows for the active range (empty on single-machine setups): local computer first, followed
    /// by each discovered remote device with its range token & cost totals.
    pub fn device_summaries(&self, key: &str, local_record: &Object) -> Vec<Object> {
        let others = self.other_devices();
        if others.is_empty() {
            return vec![];
        }
        let now = now();
        let local_bundle = local_record.get("payload").and_then(Json::as_object);
        let start = local_bundle.and_then(|b| b.get("start")).and_then(Json::number).unwrap_or(0.0);
        let day = local_bundle.and_then(|b| range_day(b, &self.local_zone()));

        let mut local_tokens = 0.0_f64;
        let mut local_cost = 0.0_f64;
        let mut local_has_cost = false;
        if let Some(bundle) = local_bundle
            && bundle.get("range") == Some(&Json::from(key))
        {
            let selected: Vec<Selected> = MODULES
                .iter()
                .filter(|module| USAGE.contains(&module.key) && self.module_enabled(module.key))
                .map(|module| {
                    (
                        module.key.to_string(),
                        module.label.clone(),
                        bundle.get(module.key).and_then(Json::as_object).cloned().unwrap_or_default(),
                    )
                })
                .collect();
            let counted = summary_usage(&selected);
            for part in counted.values() {
                if let Some(summary) = part.get("usage").and_then(|u| u.get("summary")).and_then(Json::as_object) {
                    local_tokens += summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
                    if let Some(cost) = summary.get("estimatedCostUsd").and_then(Json::number) {
                        local_cost += cost;
                        local_has_cost = true;
                    }
                }
            }
        }

        let mut rows = vec![object! {
            "id" => "local",
            "name" => self.device_name(),
            "local" => true,
            "fresh" => true,
            "updatedAt" => now,
            "tokens" => local_tokens.round() as i64,
            "costUsd" => if local_has_cost { Json::from(local_cost) } else { Json::Null },
        }];

        for device in &others {
            let dev_id = device.get("device").and_then(Json::as_str).unwrap_or("").to_string();
            if dev_id.is_empty() {
                continue;
            }
            let dev_name = device.get("name").and_then(Json::as_str).unwrap_or(&dev_id).to_string();
            let written = device.get("updatedAt").and_then(Json::number).unwrap_or(0.0);
            let fresh = now - written <= STALE && written - now <= 600.0;
            // Ignore expired device files left behind after reinstalls so single-machine layout stays clean (`DEV-4`).
            if !fresh {
                continue;
            }
            let mut dev_tokens = 0.0_f64;
            let mut dev_cost = 0.0_f64;
            let mut dev_has_cost = false;
            if let Some(entry) = entry_for(device, key, start, day.as_deref(), written, now)
                && let Some(sources) = entry.get("sources").and_then(Json::as_object)
            {
                for (source, usage) in sources.iter() {
                    if !USAGE.contains(&source.as_str()) || !self.module_enabled(source) {
                        continue;
                    }
                    if let Some(summary) = usage.get("summary").and_then(Json::as_object) {
                        dev_tokens += summary.get("totalTokens").and_then(Json::number).unwrap_or(0.0);
                        if let Some(cost) = summary.get("estimatedCostUsd").and_then(Json::number) {
                            dev_cost += cost;
                            dev_has_cost = true;
                        }
                    }
                }
            }
            rows.push(object! {
                "id" => dev_id,
                "name" => dev_name,
                "local" => false,
                "fresh" => fresh,
                "updatedAt" => written,
                "tokens" => dev_tokens.round() as i64,
                "costUsd" => if dev_has_cost { Json::from(dev_cost) } else { Json::Null },
            });
        }
        if rows.len() <= 1 { vec![] } else { rows }
    }

    /// Stops merging: this computer's file leaves the folder, so the others stop counting it, and the folder is
    /// forgotten here.
    pub fn leave_devices(&self) {
        let Some(root) = self.devices_root() else { return };
        let id = self.device_id();
        let _ = std::fs::remove_file(root.join(format!("{id}.json")));
        // A cloud drive's conflicted copies of it too, which name this computer inside.
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let path = entry.path();
            let named = path.extension().is_some_and(|extension| extension == "json")
                && read_object(&path)
                    .is_some_and(|file| file.get("device").and_then(Json::as_str) == Some(id.as_str()));
            if named {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn read_object(path: &Path) -> Option<Object> {
    std::fs::read(path).ok().and_then(|data| Json::parse(&data).ok()).and_then(|value| value.as_object().cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Object {
        Json::parse(text.as_bytes()).unwrap().as_object().cloned().unwrap()
    }

    #[test]
    fn r22_large_merges_preserve_order_numeric_keys_duplicates_and_real_zeroes() {
        let hour = |key: Json| Json::from(object! { "timestamp" => key, "requests" => 1 });
        let hours: Vec<_> = (0..1000).map(|i| hour(Json::Int(i))).collect();
        let mut mine =
            object! { "hours" => hours, "summary" => object! { "cost" => Json::Null, "requests" => i64::MAX } };
        let mut more: Vec<_> = (500..1500).rev().map(|i| hour(Json::Double(i as f64))).collect();
        more.extend([hour(Json::Double(-0.0)), hour(Json::from("0")), hour(Json::Int(1499)), hour(Json::Bool(true))]);
        merge_usage(&mut mine, &object! { "hours" => more, "summary" => object! { "cost" => 0, "requests" => 1 } });
        let rows = mine.get("hours").unwrap().as_array().unwrap();
        assert_eq!(rows.len(), 1501);
        assert_eq!(rows[1000].get("timestamp"), Some(&Json::Int(1499)));
        assert_eq!(rows[1500].get("timestamp"), Some(&Json::from("0")));
        for (i, row) in rows.iter().enumerate() {
            let expected = if i < 2 || (500..=1000).contains(&i) { 2 } else { 1 };
            assert_eq!(row.get("requests"), Some(&Json::Int(expected)));
        }
        let summary = mine.get("summary").unwrap();
        assert_eq!(summary.get("cost"), Some(&Json::Int(0)));
        assert!(summary.get("requests").and_then(Json::number).unwrap() > 0.0);
    }

    #[test]
    fn another_computers_counts_add_in_by_day_hour_and_model() {
        let mut mine = parse(
            r#"{"summary": {"totalTokens": 100, "requests": 2, "estimatedCostUsd": 0.5, "coverageRatio": 1.0},
                "models": [{"model": "opus", "totalTokens": 100, "requests": 2}],
                "days": [{"date": "2026-11-19", "totalTokens": 100, "requests": 2}],
                "hours": [{"timestamp": 1000, "totalTokens": 100}], "firstActivityAt": 50,
                "projects": [{"name": "starmeter"}]}"#,
        );
        let theirs = parse(
            r#"{"summary": {"totalTokens": 40, "requests": 1, "estimatedCostUsd": 0.25, "coverageRatio": 0.5},
                "models": [{"model": "opus", "totalTokens": 30, "requests": 1}, {"model": "haiku", "totalTokens": 10}],
                "days": [{"date": "2026-11-19", "totalTokens": 40, "requests": 1}],
                "hours": [{"timestamp": 4600, "totalTokens": 40}], "firstActivityAt": 20}"#,
        );
        merge_usage(&mut mine, &theirs);
        let summary = mine.get("summary").unwrap();
        assert_eq!(summary.get("totalTokens"), Some(&Json::Int(140)));
        assert_eq!(summary.get("requests"), Some(&Json::Int(3)));
        assert_eq!(summary.get("estimatedCostUsd").and_then(Json::number), Some(0.75));
        assert_eq!(summary.get("coverageRatio").and_then(Json::number), Some(1.0), "this computer's own ratio stays");
        let models = mine.get("models").and_then(Json::as_array).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].get("totalTokens"), Some(&Json::Int(130)));
        assert_eq!(mine.get("days").and_then(Json::as_array).unwrap()[0].get("requests"), Some(&Json::Int(3)));
        assert_eq!(mine.get("hours").and_then(Json::as_array).unwrap().len(), 2);
        assert_eq!(mine.get("firstActivityAt").and_then(Json::number), Some(20.0));
        assert!(mine.get("projects").is_some(), "this computer's projects stay; the other's never come");
    }

    /// Two computers sharing a folder: each writes its own file, reads the other's, and adds it in; leaving takes the
    /// file away.
    #[test]
    fn two_computers_share_a_folder() {
        use std::collections::HashMap;
        let base = std::env::temp_dir().join(format!("starmeter-devices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let folder = base.join("sync");
        std::fs::create_dir_all(&folder).unwrap();
        let computer = |name: &str, tokens: i64| {
            let home = base.join(name);
            let state = home.join("state");
            std::fs::create_dir_all(&state).unwrap();
            let settings = object! {
                "schema" => 1, "visible" => Json::from(vec!["summary".to_string(), "claude".to_string()]),
                "syncFolder" => folder.to_string_lossy().into_owned(), "deviceName" => name,
            };
            std::fs::write(state.join("preferences.json"), Json::Object(settings).serialized()).unwrap();
            let environment: HashMap<String, String> = [
                ("HOME", home.to_string_lossy().into_owned()),
                ("OCX_STATE_DIR", state.to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR", home.join("cache").to_string_lossy().into_owned()),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect();
            let runtime = Runtime::new(environment, "starmeter");
            let moment = now();
            let usage = object! {
                "summary" => object! { "totalTokens" => tokens, "requests" => 1, "outputTokens" => 5 },
                "days" => Json::Array(vec![object! { "date" => runtime::today(), "totalTokens" => tokens, "requests" => 1 }.into()]),
                "models" => Json::Array(vec![object! { "model" => "opus", "totalTokens" => tokens }.into()]),
            };
            let bundle = object! { "range" => "today", "start" => moment - 3600.0, "end" => moment, "claude" => usage };
            let record =
                object! { "schema" => 1, "fetchedAt" => moment, "day" => runtime::today(), "payload" => bundle };
            runtime
                .write_json_cache(&runtime.cache_path(&runtime.range_cache_name(Some("today"))), &Json::Object(record));
            runtime
        };
        let (a, b) = (computer("Mac A", 100), computer("Mac B", 40));
        assert!(a.publish_device(true));
        assert!(b.other_devices().len() == 1 && a.other_devices().is_empty(), "each reads only the other's file");
        let merged = b.with_devices("today", b.read_cache(&b.range_cache_name(Some("today"))));
        let claude = merged.get("payload").and_then(|payload| payload.get("claude")).unwrap();
        assert_eq!(claude.get("summary").and_then(|summary| summary.get("totalTokens")), Some(&Json::Int(140)));
        assert_eq!(
            merged.get("payload").and_then(|payload| payload.get("devices")),
            Some(&Json::Int(1)),
            "said beside the update time"
        );
        assert!(b.publish_device(true));
        assert_eq!(a.other_devices()[0].get("name").and_then(Json::as_str), Some("Mac B"));
        // Its own figures only: B's file says 40, not the 140 it shows.
        let written = &a.other_devices()[0];
        let theirs = written
            .get("ranges")
            .and_then(|r| r.get("today"))
            .and_then(|t| t.get("sources"))
            .and_then(|s| s.get("claude"));
        assert_eq!(theirs.and_then(|c| c.get("summary")).and_then(|s| s.get("totalTokens")), Some(&Json::Int(40)));
        // A cloud drive's conflicted copies, of B's file and of A's own: still one other computer and 140, and the
        // newer of B's two files counts.
        let devices = folder.join(FOLDER);
        let file = |runtime: &Runtime| devices.join(format!("{}.json", runtime.device_id()));
        let older = std::fs::read_to_string(file(&b)).unwrap().replace("\"updatedAt\":", "\"updatedAt\":1,\"was\":");
        std::fs::write(devices.join(format!("{}.sync-conflict-20261121-101500-ABCDEF.json", b.device_id())), older)
            .unwrap();
        std::fs::copy(file(&a), devices.join(format!("{} (conflicted copy).json", a.device_id()))).unwrap();
        assert_eq!(a.other_devices().len(), 1, "B once, and not A's own copy");
        assert!(a.other_devices()[0].get("was").is_none(), "B's newer file");
        assert!(b.other_devices().len() == 1, "A once, though its copy sits beside it");
        let merged = b.with_devices("today", b.read_cache(&b.range_cache_name(Some("today"))));
        let payload = merged.get("payload").unwrap();
        assert_eq!(
            payload.get("claude").and_then(|c| c.get("summary")).and_then(|s| s.get("totalTokens")),
            Some(&Json::Int(140))
        );
        assert_eq!(payload.get("devices"), Some(&Json::Int(1)));
        b.leave_devices();
        assert!(a.other_devices().is_empty(), "leaving takes the file away");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn another_computers_chatgpt_counts_beside_this_ones_opencodex() {
        // OpenCodex here with no log of its own to match against: this computer's ChatGPT records defer to it, but the
        // other computer's ChatGPT, counted once there, still counts.
        let opencodex = parse(r#"{"summary": {"totalTokens": 40, "requests": 1}}"#);
        let mut chatgpt = Object::new();
        add_source(&mut chatgpt, &parse(r#"{"summary": {"totalTokens": 100, "requests": 2}}"#));
        let selected = vec![
            ("opencodex".to_string(), "OpenCodex".to_string(), opencodex),
            ("codex".to_string(), "ChatGPT".to_string(), chatgpt),
        ];
        let parts = crate::dashboard::summary_usage(&selected);
        let tokens = |source: &str| {
            parts[source]
                .get("usage")
                .and_then(|usage| usage.get("summary"))
                .and_then(|summary| summary.get("totalTokens"))
                .and_then(Json::number)
        };
        assert_eq!((tokens("opencodex"), tokens("codex")), (Some(40.0), Some(100.0)), "140 in all");
    }

    #[test]
    fn a_ranges_day_is_in_the_counting_time_zone() {
        // Taipei's midnight of 2026-11-20 is 16:00 the day before in UTC: the day is the zone's the ranges use.
        let bundle = parse(r#"{"start": 1795104000.0}"#);
        let taipei = jiff::tz::TimeZone::get("Asia/Taipei").unwrap();
        assert_eq!(range_day(&bundle, &taipei).as_deref(), Some("2026-11-20"));
        assert_eq!(range_day(&bundle, &jiff::tz::TimeZone::UTC).as_deref(), Some("2026-11-19"));
        // Two computers counting in Taipei, one with a UTC system clock: the same day, so 100 and 40 add up.
        let theirs = parse(r#"{"start": 1795104000.0, "day": "2026-11-20"}"#);
        let mine = range_day(&bundle, &taipei);
        assert!(usable(&theirs, "today", 1795104000.0, mine.as_deref(), 1795110000.0, 1795110100.0));
    }

    #[test]
    fn a_failed_read_here_still_counts_the_others() {
        let mut mine = parse(r#"{"error": "无法读取：权限不足"}"#);
        let theirs = parse(r#"{"summary": {"totalTokens": 100, "requests": 2}}"#);
        add_source(&mut mine, &theirs);
        assert_eq!(mine.get("summary").and_then(|summary| summary.get("totalTokens")), Some(&Json::Int(100)));
        assert!(mine.get("error").is_none(), "the figures count: no error hides them");
        assert_eq!(mine.get("localError"), Some(&Json::from("无法读取：权限不足")));
    }

    #[test]
    fn only_the_same_stretch_of_time_and_a_recent_file() {
        let day = 86400.0;
        // Ranges by day: the same calendar day, wherever the computers are.
        let entry = parse(r#"{"start": 1000.0, "day": "2026-11-19"}"#);
        let (today, written) = (1000.0 + 8.0 * 3600.0, 1000.0 + 9.0 * 3600.0);
        assert!(
            usable(&entry, "today", today, Some("2026-11-19"), written, written + 100.0),
            "a time zone apart, the same day"
        );
        // Switched off a moment before midnight: its today is yesterday here, not today.
        let late = parse(r#"{"start": 1000.0, "day": "2026-11-19"}"#);
        assert!(!usable(&late, "today", 1000.0 + day, Some("2026-11-20"), 1000.0 + day - 2.0, 1000.0 + day + 3600.0));
        assert!(
            !usable(&entry, "today", 1000.0 + 2.0 * day, Some("2026-11-21"), written, written + 100.0),
            "another day is not"
        );
        // A file from before the day was written down: within a day, and its record of the range read since it began.
        let old = parse(r#"{"start": 1000.0}"#);
        assert!(usable(&old, "today", today, Some("2026-11-19"), written, written + 100.0));
        assert!(!usable(&old, "today", 1000.0 + day, Some("2026-11-20"), 1000.0 + day - 2.0, 1000.0 + day + 3600.0));
        // Written again just after midnight, its today still read before it: yesterday's.
        let stale = parse(r#"{"start": 1000.0, "end": 86998.0}"#);
        assert!(!usable(&stale, "today", 1000.0 + day, Some("2026-11-20"), 1000.0 + day + 2.0, 1000.0 + day + 3600.0));
        assert!(!usable(&entry, "24h", 1000.0 + 3.0 * 3600.0, None, written, written + 100.0));
        assert!(usable(&entry, "all", 0.0, None, 5000.0, 5100.0));
        assert!(!usable(&entry, "all", 0.0, None, 5000.0, 5000.0 + 3.0 * day), "a file two days old is left out");
    }

    #[test]
    fn a_computer_a_day_behind_counts_in_yesterday_and_the_last_days() {
        // A laptop closed at 23:00 on the 19th, read on the 20th: its today (the 19th) is this computer's yesterday,
        // and its last 7 days (13th–19th) lose the 13th to be this computer's (14th–20th) (UX-1).
        let device = parse(
            r#"{"ranges": {
                "today": {"day": "2026-11-19", "start": 1000.0, "sources": {"claude": {"summary": {"totalTokens": 400, "requests": 4}}}},
                "yesterday": {"day": "2026-11-18", "start": 500.0, "sources": {"claude": {"summary": {"totalTokens": 9, "requests": 1}}}},
                "7d": {"day": "2026-11-13", "start": 100.0, "sources": {"claude": {
                    "summary": {"totalTokens": 1000, "requests": 10, "estimatedCostUsd": 1.5, "coverageRatio": 1.0},
                    "days": [{"date": "2026-11-13", "totalTokens": 300, "requests": 3, "estimatedCostUsd": 0.5},
                             {"date": "2026-11-19", "totalTokens": 700, "requests": 7, "estimatedCostUsd": 1.0}],
                    "hours": [{"timestamp": 100.0, "totalTokens": 300}, {"timestamp": 90000.0, "totalTokens": 700}]}}}
            }}"#,
        );
        let (written, now) = (50_000.0, 120_000.0);
        let yesterday = entry_for(&device, "yesterday", 60_000.0, Some("2026-11-19"), written, now).unwrap();
        assert_eq!(yesterday.get("day").and_then(Json::as_str), Some("2026-11-19"), "its today, not its yesterday");
        let week = entry_for(&device, "7d", 86_500.0, Some("2026-11-14"), written, now).unwrap();
        let claude = week.get("sources").and_then(|s| s.get("claude")).and_then(Json::as_object).unwrap();
        let summary = claude.get("summary").and_then(Json::as_object).unwrap();
        assert_eq!(summary.get("totalTokens"), Some(&Json::Int(700)));
        assert_eq!(summary.get("requests"), Some(&Json::Int(7)));
        assert!((summary.get("estimatedCostUsd").and_then(Json::number).unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(summary.get("coverageRatio").and_then(Json::number), Some(1.0), "not a count: kept");
        assert_eq!(claude.get("days").and_then(Json::as_array).map(Vec::len), Some(1));
        assert_eq!(claude.get("hours").and_then(Json::as_array).map(Vec::len), Some(1));
        // Two days behind, or the same day, is not a day behind; today is never taken from another day.
        assert!(entry_for(&device, "7d", 86_500.0, Some("2026-11-15"), written, now).is_none());
        assert!(entry_for(&device, "yesterday", 60_000.0, Some("2026-11-20"), written, now).is_none());
        assert!(entry_for(&device, "today", 120_000.0, Some("2026-11-20"), written, now).is_none());
        assert!(
            entry_for(&device, "yesterday", 60_000.0, Some("2026-11-19"), written, written + 3.0 * 86_400.0).is_none()
        );
    }

    #[test]
    fn a_last_24_hours_written_hours_ago_counts_without_the_hours_before_this_ones() {
        // Another computer wrote its last 24 hours three hours ago: its two hours before this computer's last 24 come
        // off, the rest counts, on the desktop and on the Hub (UX-9).
        let written = 200_000.0;
        let now = written + 3.0 * 3600.0;
        let (theirs, start) = (written - 86_400.0, now - 86_400.0);
        let device = parse(&format!(
            r#"{{"ranges": {{"24h": {{"start": {theirs}, "sources": {{"claude": {{
                "summary": {{"totalTokens": 600, "requests": 6, "estimatedCostUsd": 3.0}},
                "hours": [{{"timestamp": {theirs}, "totalTokens": 100, "requests": 1, "estimatedCostUsd": 0.5}},
                          {{"timestamp": {}, "totalTokens": 200, "requests": 2, "estimatedCostUsd": 1.0}},
                          {{"timestamp": {}, "totalTokens": 300, "requests": 3, "estimatedCostUsd": 1.5}}]}}}}}}}}}}"#,
            theirs + 3600.0,
            start + 3600.0,
        ));
        let summary = |entry: Object| {
            entry.get("sources").and_then(|s| s.get("claude")).and_then(|c| c.get("summary")).cloned().unwrap()
        };
        let desk = summary(entry_for(&device, "24h", start, None, written, now).expect("counted"));
        // The two-hour freshness tolerance is not an extension of the counting window.
        let earlier = summary(entry_for(&device, "24h", theirs + 3700.0, None, written, written + 3700.0).unwrap());
        assert_eq!(earlier.get("totalTokens"), Some(&Json::Int(500)));
        assert_eq!(desk.get("totalTokens"), Some(&Json::Int(300)));
        assert_eq!(desk.get("requests"), Some(&Json::Int(3)));
        assert!((desk.get("estimatedCostUsd").and_then(Json::number).unwrap() - 1.5).abs() < 1e-9);
        let ranges = device.get("ranges").and_then(Json::as_object).unwrap();
        let hub = summary(behind_entry_by_window(ranges, "24h", written, now).expect("counted on the Hub"));
        assert_eq!(hub.get("totalTokens"), Some(&Json::Int(300)));
        // A day old, nothing of it is in this computer's last 24 hours.
        assert!(entry_for(&device, "24h", start + 86_400.0, None, written, now + 86_400.0).is_none());
    }

    #[test]
    fn the_hub_takes_a_day_old_today_as_yesterday_by_the_computers_own_window() {
        let ranges = parse(
            r#"{
                "today": {"day": "2026-11-19", "start": 1000.0, "validFrom": 1000.0, "validUntil": 87400.0,
                          "sources": {"claude": {"summary": {"totalTokens": 400}}}},
                "7d": {"day": "2026-11-13", "start": 1000.0, "validFrom": 519400.0, "validUntil": 605800.0,
                       "sources": {"claude": {"summary": {"totalTokens": 1000},
                                   "days": [{"date": "2026-11-13", "totalTokens": 300}]}}}
            }"#,
        );
        let yesterday = behind_entry_by_window(&ranges, "yesterday", 80_000.0, 90_000.0).unwrap();
        assert_eq!(yesterday.get("day").and_then(Json::as_str), Some("2026-11-19"));
        assert!(behind_entry_by_window(&ranges, "yesterday", 80_000.0, 80_000.0).is_none(), "still its today");
        assert!(behind_entry_by_window(&ranges, "yesterday", 80_000.0, 87_400.0 + 90_000.0).is_none(), "two days old");
        let week = behind_entry_by_window(&ranges, "7d", 600_000.0, 610_000.0).unwrap();
        let total = week
            .get("sources")
            .and_then(|s| s.get("claude"))
            .and_then(|c| c.get("summary"))
            .and_then(|s| s.get("totalTokens"));
        assert_eq!(total, Some(&Json::Int(700)));
        assert!(behind_entry_by_window(&ranges, "today", 80_000.0, 90_000.0).is_none());
    }

    #[test]
    fn trimming_a_window_takes_off_each_model_in_proportion_and_keeps_their_names() {
        let removed = [Json::from(object! { "totalTokens" => 40, "requests" => 1, "estimatedCostUsd" => 0.5 })];
        let mut usage = object! {
            "summary" => object! { "totalTokens" => 100, "requests" => 2, "estimatedCostUsd" => 1.5 },
            "models" => Json::Array(vec![
                object! { "model" => "one", "totalTokens" => 60, "requests" => 1, "estimatedCostUsd" => 1.0 }.into(),
                object! { "model" => "two", "totalTokens" => 40, "requests" => 1, "estimatedCostUsd" => 0.5 }.into(),
            ]),
        };
        take_off(&mut usage, &removed);
        let rows = usage.get("models").unwrap().as_array().unwrap().clone();
        let field = |i: usize, name: &str| rows[i].get(name).and_then(Json::number).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get("model").and_then(Json::as_str), Some("one"));
        assert_eq!(rows[1].get("model").and_then(Json::as_str), Some("two"));
        // 60 tokens left of 100: 36 and 24, in whole tokens, adding up to the tool's.
        assert_eq!(rows[0].get("totalTokens"), Some(&Json::Int(36)));
        assert_eq!(rows[1].get("totalTokens"), Some(&Json::Int(24)));
        assert_eq!(field(0, "requests") + field(1, "requests"), 1.0);
        assert!((field(0, "estimatedCostUsd") + field(1, "estimatedCostUsd") - 1.0).abs() < 1e-9);
        assert!((field(0, "estimatedCostUsd") - 2.0 / 3.0).abs() < 1e-9);
        // Shares of an odd number still add up: 7 of 10 tokens over 3, 3 and 4.
        let mut odd = object! {
            "summary" => object! { "totalTokens" => 10 },
            "models" => Json::Array(vec![
                object! { "model" => "a", "totalTokens" => 3 }.into(),
                object! { "model" => "b", "totalTokens" => 3 }.into(),
                object! { "model" => "c", "totalTokens" => 4 }.into(),
            ]),
        };
        take_off(&mut odd, &[object! { "totalTokens" => 3 }.into()]);
        let shares: Vec<f64> = odd
            .get("models")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row.get("totalTokens").and_then(Json::number).unwrap())
            .collect();
        assert_eq!(shares.iter().sum::<f64>(), 7.0);
        // Everything taken off: no model rows of nothing.
        take_off(&mut usage, &[object! { "totalTokens" => 60, "requests" => 1, "estimatedCostUsd" => 1.0 }.into()]);
        assert!(usage.get("models").unwrap().as_array().unwrap().is_empty());
        // A sole model keeps its name with what is left.
        let mut sole = object! {
            "summary" => object! { "totalTokens" => 100 },
            "models" => Json::Array(vec![object! { "model" => "one", "totalTokens" => 100 }.into()]),
        };
        take_off(&mut sole, &removed);
        let rows = sole.get("models").unwrap().as_array().unwrap();
        assert_eq!(rows[0].get("model").and_then(Json::as_str), Some("one"));
        assert_eq!(rows[0].get("totalTokens"), Some(&Json::Int(60)));
    }

    #[test]
    fn token_only_usage_is_not_empty_when_request_counts_are_zero() {
        let entry = object! { "sources" => object! {
            "codex" => object! { "summary" => object! { "requests" => 0, "totalTokens" => 120 } }
        } };
        assert!(without_first_day(&entry, "2026-11-15", 90_000.0).is_none());
        assert!(without_hours_before(&entry, 90_000.0, true).is_none());
    }

    #[test]
    fn per_machine_scope_switches_between_merged_local_and_remote_computer() {
        let base = std::env::temp_dir().join(format!("starmeter-devices-scope-{}", crate::runtime::random_hex(8)));
        let folder = base.join("shared");
        std::fs::create_dir_all(&folder).unwrap();
        let make = |label: &str, name: &str| {
            let state = base.join(format!("{label}-state"));
            let cache = base.join(format!("{label}-cache"));
            std::fs::create_dir_all(&state).unwrap();
            std::fs::create_dir_all(&cache).unwrap();
            let mut prefs = crate::preferences::defaults();
            prefs.insert("visible", Json::from(vec!["summary".to_string(), "claude".to_string(), "codex".to_string()]));
            prefs.insert("syncFolder", folder.to_string_lossy().into_owned());
            prefs.insert("deviceName", name);
            std::fs::write(state.join("preferences.json"), Json::Object(prefs).serialized()).unwrap();
            let mut env = std::collections::HashMap::new();
            env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
            env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
            Runtime::new(env, "starmeter")
        };
        let a = make("a", "MacBook Pro");
        let b = make("b", "Mac Studio");
        let start = now() - 600.0;
        let write_today = |rt: &Runtime, claude_tok: i64, codex_tok: i64| {
            let mut payload = object! {
                "range" => "today", "start" => start, "end" => now(),
                "claude" => object! {
                    "summary" => object! { "totalTokens" => claude_tok, "requests" => 1, "estimatedCostUsd" => 1.0, "coverageRatio" => 1.0 },
                    "models" => Json::Array(vec![]), "days" => Json::Array(vec![]), "hours" => Json::Array(vec![]),
                },
            };
            if codex_tok > 0 {
                payload.insert(
                    "codex",
                    object! {
                        "summary" => object! { "totalTokens" => codex_tok, "requests" => 2, "estimatedCostUsd" => 2.0, "coverageRatio" => 1.0 },
                        "models" => Json::Array(vec![]), "days" => Json::Array(vec![]), "hours" => Json::Array(vec![]),
                    },
                );
            }
            let record =
                object! { "schema" => 1, "fetchedAt" => now(), "day" => runtime::today(), "payload" => payload };
            rt.write_json_cache(&rt.cache_path(&rt.range_cache_name(Some("today"))), &Json::Object(record));
        };
        write_today(&a, 100, 0);
        write_today(&b, 400, 250);
        assert!(a.publish_device(true));
        assert!(b.publish_device(true));

        let raw_a = a.read_cache(&a.range_cache_name(Some("today")));
        let tok = |rec: &Object, src: &str| {
            rec.get("payload")
                .and_then(|p| p.get(src))
                .and_then(|s| s.get("summary"))
                .and_then(|s| s.get("totalTokens"))
                .and_then(Json::integer)
        };

        // 1) "all" merges both machines (100 + 400 = 500 for claude, 250 for codex).
        let merged = a.with_devices_scope("today", raw_a.clone(), "all");
        assert_eq!(tok(&merged, "claude"), Some(500));
        assert_eq!(tok(&merged, "codex"), Some(250));

        // 2) "local" shows ONLY A (100 for claude, no codex).
        let local = a.with_devices_scope("today", raw_a.clone(), "local");
        assert_eq!(tok(&local, "claude"), Some(100));
        assert_eq!(tok(&local, "codex"), None);

        // 3) Remote by id or by name shows ONLY B (400 for claude, 250 for codex).
        let remote_by_id = a.with_devices_scope("today", raw_a.clone(), &b.device_id());
        assert_eq!(tok(&remote_by_id, "claude"), Some(400));
        assert_eq!(tok(&remote_by_id, "codex"), Some(250));
        assert_eq!(
            remote_by_id.get("payload").and_then(|p| p.get("deviceName")).and_then(Json::as_str),
            Some("Mac Studio")
        );
        let remote_by_name = a.with_devices_scope("today", raw_a.clone(), "mac studio");
        assert_eq!(tok(&remote_by_name, "claude"), Some(400));

        // 4) Unknown scope gracefully falls back to merged "all".
        let fallback = a.with_devices_scope("today", raw_a.clone(), "missing-device");
        assert_eq!(tok(&fallback, "claude"), Some(500));

        // 5) device_summaries lists local first, then Mac Studio with accurate per-machine totals.
        let list = a.device_summaries("today", &raw_a);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].get("id").and_then(Json::as_str), Some("local"));
        assert_eq!(list[0].get("tokens").and_then(Json::integer), Some(100));
        assert_eq!(list[1].get("name").and_then(Json::as_str), Some("Mac Studio"));
        assert_eq!(list[1].get("tokens").and_then(Json::integer), Some(650));

        // A display name cannot shadow "all" or a different machine's stable id.
        let renamed = make("a", "All");
        assert_eq!(tok(&renamed.with_devices_scope("today", raw_a.clone(), "all"), "claude"), Some(500));
        let renamed = make("a", &b.device_id());
        assert_eq!(tok(&renamed.with_devices_scope("today", raw_a, &b.device_id()), "claude"), Some(400));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remote_only_view_counts_remote_chatgpt_even_when_local_uses_opencodex() {
        let base = std::env::temp_dir().join(format!("starmeter-dev1-{}", runtime::random_hex(8)));
        let folder = base.join("sync");
        std::fs::create_dir_all(&folder).unwrap();
        let make = |label: &str, name: &str, visible: Vec<&str>| {
            let state = base.join(format!("{label}-state"));
            let cache = base.join(format!("{label}-cache"));
            std::fs::create_dir_all(&state).unwrap();
            std::fs::create_dir_all(&cache).unwrap();
            let mut prefs = crate::preferences::defaults();
            prefs.insert("visible", Json::from(visible.into_iter().map(String::from).collect::<Vec<_>>()));
            prefs.insert("syncFolder", folder.to_string_lossy().into_owned());
            prefs.insert("deviceName", name);
            std::fs::write(state.join("preferences.json"), Json::Object(prefs).serialized()).unwrap();
            let mut env = std::collections::HashMap::new();
            env.insert("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned());
            env.insert("OCX_CACHE_DIR".into(), cache.to_string_lossy().into_owned());
            Runtime::new(env, "starmeter")
        };
        let a = make("a", "MacBook", vec!["summary", "opencodex", "codex"]);
        let b = make("b", "Linux", vec!["summary", "codex"]);
        let start = now() - 600.0;
        let rec_a = object! {
            "schema" => 1, "fetchedAt" => now(), "day" => runtime::today(),
            "payload" => object! {
                "range" => "today", "start" => start, "end" => now(),
                "opencodex" => object! {
                    "summary" => object! { "totalTokens" => 40, "requests" => 1, "estimatedCostUsd" => 0.1, "coverageRatio" => 1.0 },
                    "models" => Json::Array(vec![]), "days" => Json::Array(vec![]), "hours" => Json::Array(vec![]),
                },
            }
        };
        let rec_b = object! {
            "schema" => 1, "fetchedAt" => now(), "day" => runtime::today(),
            "payload" => object! {
                "range" => "today", "start" => start, "end" => now(),
                "codex" => object! {
                    "summary" => object! { "totalTokens" => 100, "requests" => 2, "estimatedCostUsd" => 0.5, "coverageRatio" => 1.0 },
                    "models" => Json::Array(vec![]), "days" => Json::Array(vec![]), "hours" => Json::Array(vec![]),
                },
            }
        };
        a.write_json_cache(&a.cache_path(&a.range_cache_name(Some("today"))), &Json::Object(rec_a));
        b.write_json_cache(&b.cache_path(&b.range_cache_name(Some("today"))), &Json::Object(rec_b));
        assert!(a.publish_device(true));
        assert!(b.publish_device(true));

        let raw_a = a.read_cache(&a.range_cache_name(Some("today")));
        let remote = a.with_devices_scope("today", raw_a, &b.device_id());
        let bundle = remote.get("payload").and_then(Json::as_object).unwrap();
        let selected: Vec<Selected> = MODULES
            .iter()
            .filter(|m| USAGE.contains(&m.key) && a.module_enabled(m.key))
            .map(|m| {
                (
                    m.key.to_string(),
                    m.label.clone(),
                    bundle.get(m.key).and_then(Json::as_object).cloned().unwrap_or_default(),
                )
            })
            .collect();
        let counted = summary_usage(&selected);
        let codex_summary_tok = counted
            .get("codex")
            .and_then(|c| c.get("usage"))
            .and_then(|u| u.get("summary"))
            .and_then(|s| s.get("totalTokens"))
            .and_then(Json::integer);
        // DEV-1: remote direct ChatGPT (100) MUST count in Summary even though local A has OpenCodex enabled!
        assert_eq!(codex_summary_tok, Some(100));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn merge_usage_does_not_double_hour_timestamp_when_two_devices_overlap() {
        // HUB-17 regression test: merging hourly rows aligned by `timestamp` must never sum `timestamp` itself.
        let mut a = parse(
            r#"{
                "summary": {"totalTokens": 100, "requests": 1, "estimatedCostUsd": 0.25},
                "hours": [{"timestamp": 1764637200, "totalTokens": 100, "requests": 1, "estimatedCostUsd": 0.25}]
            }"#,
        );
        let b = parse(
            r#"{
                "summary": {"totalTokens": 250, "requests": 2, "estimatedCostUsd": 0.75},
                "hours": [{"timestamp": 1764637200, "totalTokens": 250, "requests": 2, "estimatedCostUsd": 0.75}]
            }"#,
        );
        merge_usage(&mut a, &b);
        let hours = a.get("hours").and_then(Json::as_array).unwrap();
        assert_eq!(hours.len(), 1);
        let row = hours[0].as_object().unwrap();
        assert_eq!(row.get("timestamp").and_then(Json::integer), Some(1764637200));
        assert_eq!(row.get("totalTokens").and_then(Json::integer), Some(350));
        assert_eq!(row.get("requests").and_then(Json::integer), Some(3));
    }

    #[test]
    fn hub_range_freshness_respects_device_local_window_across_timezones() {
        // HUB-12: Hub at 2026-12-01 18:00 UTC; UTC+8 device is already 2026-12-02 02:00 +08:00
        // so its `today` started at 2026-12-01 16:00 UTC (start = 1764604800).
        let now_utc: f64 = 1764612000.0; // 2026-12-01 18:00:00 UTC
        let start_utc8_today: f64 = 1764604800.0; // 2026-12-01 16:00:00 UTC = 2026-12-02 00:00:00 +08:00
        let entry_fresh = object! {
            "start" => start_utc8_today,
            "end" => now_utc,
            "day" => "2026-12-02",
        };
        assert!(range_is_fresh(&entry_fresh, "today", now_utc - 60.0, now_utc));

        // Yesterday's `today` from the same UTC+8 machine (started 2026-11-30 16:00 UTC) must NOT count anymore.
        let entry_stale = object! {
            "start" => start_utc8_today - 86400.0,
            "end" => start_utc8_today - 60.0,
            "day" => "2026-12-01",
        };
        assert!(!range_is_fresh(&entry_stale, "today", now_utc - 3600.0, now_utc));
    }

    #[test]
    fn expired_selected_remote_device_falls_back_to_all() {
        // DEV-5: if the selected remote device expired (> 2 days old), homepage falls back to merged view instead of 0.
        let base = std::env::temp_dir().join(format!("starmeter-dev5-{}", crate::runtime::random_hex(8)));
        let sync_dir = base.join("sync");
        let a_dir = base.join("a");
        std::fs::create_dir_all(sync_dir.join(FOLDER)).unwrap();
        std::fs::create_dir_all(&a_dir).unwrap();
        let a = Runtime::new(
            std::collections::HashMap::from([
                ("OCX_STATE_DIR".into(), a_dir.to_string_lossy().into_owned()),
                ("OCX_CACHE_DIR".into(), base.join("ac").to_string_lossy().into_owned()),
            ]),
            "starmeter",
        );
        crate::preferences::update(&a_dir, "sync-folder", Some(&sync_dir.to_string_lossy()), None).unwrap();
        let expired_file = object! {
            "schema" => SCHEMA,
            "device" => "deadbeef12345678",
            "name" => "Old Mac",
            "updatedAt" => now() - 5.0 * 86400.0,
            "ranges" => object! { "today" => object! { "day" => "2026-01-01", "sources" => object! {} } },
        };
        std::fs::write(sync_dir.join(FOLDER).join("deadbeef12345678.json"), Json::Object(expired_file).serialized())
            .unwrap();

        let (start, _) = crate::range_usage::range_bounds("today", now(), &a.local_zone());
        let local_rec = object! {
            "schema" => 1, "fetchedAt" => now(), "day" => runtime::today(),
            "payload" => object! {
                "range" => "today", "start" => start, "end" => now(),
                "claude" => object! {
                    "summary" => object! { "totalTokens" => 500, "requests" => 3, "estimatedCostUsd" => 1.0, "coverageRatio" => 1.0 },
                    "models" => Json::Array(vec![]), "days" => Json::Array(vec![]), "hours" => Json::Array(vec![]),
                },
            }
        };
        let resolved = a.with_devices_scope("today", local_rec, "deadbeef12345678");
        let payload = resolved.get("payload").and_then(Json::as_object).unwrap();
        assert_eq!(payload.get("deviceScope").and_then(Json::as_str), Some("all"));
        assert_eq!(
            payload
                .get("claude")
                .and_then(|c| c.get("summary"))
                .and_then(|s| s.get("totalTokens"))
                .and_then(Json::integer),
            Some(500)
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn concurrent_first_launch_device_id_converges_to_one_id() {
        let base = std::env::temp_dir().join(format!("starmeter-devid-{}", crate::runtime::random_hex(8)));
        let state = base.join("state");
        let cache = base.join("cache");
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let s = state.to_string_lossy().into_owned();
                let c = cache.to_string_lossy().into_owned();
                std::thread::spawn(move || {
                    let rt = Runtime::new(
                        std::collections::HashMap::from([("OCX_STATE_DIR".into(), s), ("OCX_CACHE_DIR".into(), c)]),
                        "starmeter",
                    );
                    rt.device_id()
                })
            })
            .collect();
        let ids: std::collections::HashSet<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(ids.len(), 1, "R14-11: concurrent first launches must agree on a single device_id");
        let on_disk = std::fs::read_to_string(state.join("device-id")).unwrap();
        assert_eq!(on_disk.trim(), ids.into_iter().next().unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }
}
