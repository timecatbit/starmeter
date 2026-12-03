//! 15-second sliding window output rate & 60-second recent tool activity calculator shared by the CLI agent
//! (`starmeter agent`) and the desktop Hub heartbeat thread (`crates/core/src/hub_sync.rs`).
//!
//! Design (`crates/hub/DESIGN.md` §5.1, §6.2):
//! - Rate is computed at the source from local cumulative today output tokens per tool.
//! - Window: `(latest - oldest_within_15s) / elapsed_secs`, keeping samples from the last 20 seconds.
//! - If elapsed span is `< 2.0s`, reuse the previous rate (unless idle >= 15s, in which case 0).
//! - Midnight rollover (`day` changes) clears the window; cumulative decrease (log cleared/pruned) resets the
//!   baseline and reports 0 for that tick rather than a bogus negative or huge delta.

use std::collections::{BTreeMap, VecDeque};

const WINDOW_SECS: f64 = 15.0;
const RETAIN_SECS: f64 = 20.0;
const MIN_SPAN_SECS: f64 = 2.0;
const RECENT_ACTIVE_SECS: f64 = 60.0;

#[derive(Clone, Debug)]
struct Sample {
    at: f64,
    tools: BTreeMap<String, i64>,
    total: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RateSnapshot {
    pub output_rate: f64,
    pub tool_rates: BTreeMap<String, f64>,
    pub recent_tools: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RateWindow {
    day: String,
    samples: VecDeque<Sample>,
    last_increase: BTreeMap<String, f64>,
    last_rate: f64,
    last_tool_rates: BTreeMap<String, f64>,
}

fn round1(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 { 0.0 } else { (v * 10.0).round() / 10.0 }
}

impl RateWindow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.last_increase.clear();
        self.last_rate = 0.0;
        self.last_tool_rates.clear();
    }

    /// Records a local reading of today's cumulative output tokens per tool and returns the updated 15s rate
    /// plus the list of tools that saw an output increase within the last 60 seconds.
    pub fn record(&mut self, now: f64, day: &str, tool_outputs: BTreeMap<String, i64>) -> RateSnapshot {
        if !now.is_finite() {
            return self.snapshot(now);
        }
        if self.day != day {
            self.day = day.to_string();
            self.clear();
        }
        let total: i64 = tool_outputs.values().copied().filter(|&v| v > 0).sum();

        // Check against the most recent sample on the same day.
        if let Some(prev) = self.samples.back() {
            // Clock went backwards: keep monotonic time by resetting sample buffer.
            if now < prev.at {
                self.samples.clear();
                self.last_rate = 0.0;
                self.last_tool_rates.clear();
            } else {
                let mut decreased = total < prev.total;
                if !decreased {
                    for (tool, &prev_v) in &prev.tools {
                        let cur_v = tool_outputs.get(tool).copied().unwrap_or(0);
                        if cur_v < prev_v {
                            decreased = true;
                            break;
                        }
                    }
                }
                if decreased {
                    // Cumulative dropped (logs deleted/rotated): do not compute a rate for this tick and restart window.
                    self.samples.clear();
                    self.samples.push_back(Sample { at: now, tools: tool_outputs, total });
                    self.last_rate = 0.0;
                    self.last_tool_rates.clear();
                    return self.snapshot(now);
                }
                for (tool, &cur_v) in &tool_outputs {
                    let prev_v = prev.tools.get(tool).copied().unwrap_or(0);
                    if cur_v > prev_v {
                        self.last_increase.insert(tool.clone(), now);
                    }
                }
            }
        }

        self.samples.push_back(Sample { at: now, tools: tool_outputs, total });
        while self.samples.len() > 1 && self.samples.front().is_some_and(|s| now - s.at > RETAIN_SECS) {
            self.samples.pop_front();
        }
        self.last_increase.retain(|_, &mut t| now >= t && now - t <= RECENT_ACTIVE_SECS);

        self.recompute(now);
        self.snapshot(now)
    }

    fn recompute(&mut self, now: f64) {
        let Some(latest) = self.samples.back() else {
            self.last_rate = 0.0;
            self.last_tool_rates.clear();
            return;
        };

        // Pick the earliest sample within the 15-second window [now - 15s, now].
        let cutoff = now - WINDOW_SECS;
        let anchor = self.samples.iter().find(|s| s.at >= cutoff).unwrap_or(latest);
        let span = latest.at - anchor.at;
        if span < MIN_SPAN_SECS {
            // If nothing has increased in the last 15 seconds, return 0 rather than sticking at a stale rate.
            let any_recent = self.last_increase.values().any(|&t| now >= t && now - t < WINDOW_SECS);
            if !any_recent {
                self.last_rate = 0.0;
                self.last_tool_rates.clear();
            }
            return;
        }

        let total_delta = (latest.total - anchor.total).max(0) as f64;
        self.last_rate = round1(total_delta / span);

        let mut per_tool = BTreeMap::new();
        for (tool, &cur_v) in &latest.tools {
            let old_v = anchor.tools.get(tool).copied().unwrap_or(0);
            let delta = (cur_v - old_v).max(0) as f64;
            let rate = round1(delta / span);
            if rate > 0.0 {
                per_tool.insert(tool.clone(), rate);
            }
        }
        self.last_tool_rates = per_tool;
    }

    /// Returns the latest computed rate & 60-second recently active tools at `now`.
    pub fn snapshot(&self, now: f64) -> RateSnapshot {
        let mut recent_tools: Vec<String> = self
            .last_increase
            .iter()
            .filter(|(_, t)| now.is_finite() && now >= **t && now - **t <= RECENT_ACTIVE_SECS)
            .map(|(k, _)| k.clone())
            .collect();
        recent_tools.sort();
        // If no sample arrived for > 15s, rate decays to 0 cleanly even without a new record().
        let stale = self.samples.back().is_none_or(|s| now - s.at >= WINDOW_SECS);
        if stale {
            RateSnapshot { output_rate: 0.0, tool_rates: BTreeMap::new(), recent_tools }
        } else {
            RateSnapshot { output_rate: self.last_rate, tool_rates: self.last_tool_rates.clone(), recent_tools }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(pairs: &[(&str, i64)]) -> BTreeMap<String, i64> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
    }

    #[test]
    fn steady_output_measures_accurate_rate() {
        let mut win = RateWindow::new();
        let s0 = win.record(100.0, "2026-12-03", tools(&[("claude", 1000), ("codex", 500)]));
        assert_eq!(s0.output_rate, 0.0);
        assert!(s0.recent_tools.is_empty(), "initial read must not mark prior daily usage as currently active");

        let s1 = win.record(102.0, "2026-12-03", tools(&[("claude", 1200), ("codex", 600)]));
        assert_eq!(s1.output_rate, 150.0);
        assert_eq!(s1.tool_rates.get("claude"), Some(&100.0));
        assert_eq!(s1.tool_rates.get("codex"), Some(&50.0));
        assert_eq!(s1.recent_tools, vec!["claude", "codex"]);

        let s2 = win.record(110.0, "2026-12-03", tools(&[("claude", 2000), ("codex", 1000)]));
        assert_eq!(s2.output_rate, 150.0);
        assert_eq!(s2.tool_rates.get("claude"), Some(&100.0));
        assert_eq!(s2.tool_rates.get("codex"), Some(&50.0));
    }

    #[test]
    fn sudden_burst_averages_and_decays_cleanly() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-03", tools(&[("claude", 0)]));
        let burst = win.record(2.0, "2026-12-03", tools(&[("claude", 3000)]));
        assert_eq!(burst.output_rate, 1500.0);

        let mid = win.record(12.0, "2026-12-03", tools(&[("claude", 3000)]));
        assert_eq!(mid.output_rate, 250.0);
    }

    #[test]
    fn stops_and_returns_to_zero_within_15_seconds() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-03", tools(&[("claude", 0)]));
        win.record(2.0, "2026-12-03", tools(&[("claude", 400)]));
        for t in [4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0] {
            win.record(t, "2026-12-03", tools(&[("claude", 400)]));
        }
        // At t=17.0, 15s window is [2.0..17.0] where output stayed flat at 400 -> 0.0 tok/s!
        let done = win.record(17.0, "2026-12-03", tools(&[("claude", 400)]));
        assert_eq!(done.output_rate, 0.0);
        assert!(done.tool_rates.is_empty());
        // Still considered recently active within 60s (17 - 2 = 15 <= 60).
        assert_eq!(done.recent_tools, vec!["claude"]);
        // Past 60s, no longer recently active.
        let idle = win.record(63.0, "2026-12-03", tools(&[("claude", 400)]));
        assert!(idle.recent_tools.is_empty());
    }

    #[test]
    fn sub_two_second_span_keeps_previous_rate() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-03", tools(&[("claude", 0)]));
        let s1 = win.record(2.0, "2026-12-03", tools(&[("claude", 200)]));
        assert_eq!(s1.output_rate, 100.0);

        // Next reading arrives only 0.5s later while the oldest sample in [now-15s] is still 0.0 -> span = 2.5s.
        let s2 = win.record(2.5, "2026-12-03", tools(&[("claude", 250)]));
        assert_eq!(s2.output_rate, 100.0);

        // Force a fresh short window (< 2s span) right after a recent increase: keeps previous rate.
        let mut win2 = RateWindow::new();
        win2.record(0.0, "2026-12-03", tools(&[("claude", 0)]));
        win2.record(2.0, "2026-12-03", tools(&[("claude", 200)]));
        // Jump ahead by 14.5s so cutoff = 1.5s; only sample at 2.0 and 16.5 remain -> span = 14.5s.
        // Now simulate a tick only 1.0s after 2.0 when earlier sample dropped out:
        win2.samples.pop_front(); // leaves only t=2.0
        let kept = win2.record(3.0, "2026-12-03", tools(&[("claude", 300)]));
        assert_eq!(kept.output_rate, 100.0, "span < 2s should keep previous rate");
    }

    #[test]
    fn midnight_day_change_resets_window() {
        let mut win = RateWindow::new();
        win.record(100.0, "2026-12-03", tools(&[("claude", 1000)]));
        let active = win.record(104.0, "2026-12-03", tools(&[("claude", 1400)]));
        assert_eq!(active.output_rate, 100.0);

        let next_day = win.record(106.0, "2026-12-04", tools(&[("claude", 50)]));
        assert_eq!(next_day.output_rate, 0.0);
        assert!(next_day.recent_tools.is_empty());
    }

    #[test]
    fn cumulative_decrease_does_not_produce_rate_spike() {
        let mut win = RateWindow::new();
        win.record(100.0, "2026-12-03", tools(&[("claude", 5000)]));
        win.record(104.0, "2026-12-03", tools(&[("claude", 5400)]));
        // Log file pruned: cumulative drops from 5400 to 1000.
        let dropped = win.record(106.0, "2026-12-03", tools(&[("claude", 1000)]));
        assert_eq!(dropped.output_rate, 0.0);
        assert!(dropped.tool_rates.is_empty());

        // Subsequent real increase computes normally from the new 1000 baseline.
        let recovered = win.record(110.0, "2026-12-03", tools(&[("claude", 1400)]));
        assert_eq!(recovered.output_rate, 100.0);
    }
}
