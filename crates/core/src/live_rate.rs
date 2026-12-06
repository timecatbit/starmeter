//! Output Token/s & 60-second recent tool activity calculator shared by the CLI agent (`starmeter agent`) and
//! the desktop Hub heartbeat thread (`crates/core/src/hub_sync.rs`).
//!
//! Design (`crates/hub/DESIGN.md` §5.1, §6.2; `LIVE-RATE-1`):
//! - Rate is computed at the source from local cumulative today output tokens per tool using the same 5-second
//!   step-hold rule as `LiveFeed` (`app/ui/src/lib/live.ts`):
//!   - Hold duration = `max(5.0s, 2 * read_interval + 1.5s)` (5.5s at 2s live reads; longer at slow normal reads).
//!   - First output burst after silence spreads over `hold_secs`; continuous output streams divide each delta by
//!     the elapsed span since the previous output reading so steady streams report exact Token/s without oscillation.
//!   - Large single-tick turn-end batch flushes (`> 3,000` tokens) spread over `clamp(delta / 250, hold_secs, 60s)`
//!     so a completed thinking turn never spikes to thousands of Token/s.
//! - Midnight rollover (`day` changes) clears the window; cumulative decrease (log cleared/pruned) resets the
//!   baseline and reports 0 for that tick rather than a bogus negative or huge delta.

use std::collections::BTreeMap;

const HOLD_MIN_SECS: f64 = 5.0;
const DEFAULT_INTERVAL_SECS: f64 = 2.0;
const BATCH_FLUSH_TOKENS: f64 = 3_000.0;
const BATCH_FLUSH_BASE_RATE: f64 = 250.0;
const MAX_BATCH_SECS: f64 = 60.0;
const RECENT_ACTIVE_SECS: f64 = 60.0;

#[derive(Clone, Debug, Default)]
struct ToolTrack {
    last_total: i64,
    last_output_at: Option<f64>,
    last_rate: f64,
    /// Active step-held segments `(rate, expires_at, interval_based)`.
    /// Interval-based segments always end on the next output reading (`R13-7`);
    /// only hold-amortized (area-preserving) segments overlay without truncation (`LIVE-RATE-3`).
    holds: Vec<(f64, f64, bool)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RateSnapshot {
    pub output_rate: f64,
    pub tool_rates: BTreeMap<String, f64>,
    pub recent_tools: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct RateWindow {
    day: String,
    last_read_at: Option<f64>,
    interval_secs: f64,
    tools: BTreeMap<String, ToolTrack>,
    last_increase: BTreeMap<String, f64>,
}

impl Default for RateWindow {
    fn default() -> Self {
        Self {
            day: String::new(),
            last_read_at: None,
            interval_secs: DEFAULT_INTERVAL_SECS,
            tools: BTreeMap::new(),
            last_increase: BTreeMap::new(),
        }
    }
}

fn round1(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 { 0.0 } else { (v * 10.0).round() / 10.0 }
}

impl RateWindow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.last_read_at = None;
        self.interval_secs = DEFAULT_INTERVAL_SECS;
        self.tools.clear();
        self.last_increase.clear();
    }

    /// Effective hold duration in seconds: `max(5.0, 2 * interval + 1.5)` (`LIVE-RATE-1` / `LIVE-HOLD-1`).
    pub fn hold_secs(&self) -> f64 {
        (2.0 * self.interval_secs + 1.5).max(HOLD_MIN_SECS)
    }

    /// Records a local reading of today's cumulative output tokens per tool and returns the updated step-held
    /// rate plus the list of tools that saw an output increase within the last 60 seconds.
    pub fn record(&mut self, now: f64, day: &str, tool_outputs: BTreeMap<String, i64>) -> RateSnapshot {
        if !now.is_finite() {
            return self.snapshot(now);
        }
        if self.day != day {
            self.day = day.to_string();
            self.clear();
        }

        // First reading on this day or monotonic clock jump backward: record baseline with 0 rate.
        let Some(prev_read) = self.last_read_at else {
            self.reset_baseline(now, tool_outputs);
            return self.snapshot(now);
        };
        if now < prev_read {
            self.clear();
            self.reset_baseline(now, tool_outputs);
            return self.snapshot(now);
        }

        let dt = now - prev_read;
        if dt >= 0.5 {
            self.interval_secs = dt.clamp(1.0, 60.0);
        }
        let hold = self.hold_secs();
        let min_span = (self.interval_secs * 0.75).max(1.0);

        // R13-2: disappearing tools only remove themselves without resetting sibling tools.
        self.tools.retain(|tool, _| tool_outputs.contains_key(tool));

        for (tool, raw_v) in tool_outputs {
            let cur_v = raw_v.max(0);
            // R13-2: a tool appearing for the first time after baseline establishes its own baseline with 0 delta.
            let Some(track) = self.tools.get_mut(&tool) else {
                self.tools.insert(
                    tool,
                    ToolTrack { last_total: cur_v, last_output_at: None, last_rate: 0.0, holds: Vec::new() },
                );
                continue;
            };
            track.holds.retain(|&(_, exp, _)| now < exp);
            if cur_v < track.last_total {
                // Log file pruned/rotated for this tool: restart only this tool's baseline.
                track.last_total = cur_v;
                track.last_output_at = None;
                track.last_rate = 0.0;
                track.holds.clear();
                continue;
            }
            let delta = cur_v - track.last_total;
            track.last_total = cur_v;
            if delta > 0 {
                self.last_increase.insert(tool, now);
                let delta_f = delta as f64;
                // R13-7: any prior interval-based segment always ends when the next output reading arrives
                // so its area stays exact (`rate * dt == delta`) and never double-counts.
                track.holds.retain(|&(_, _, interval_based)| !interval_based);
                let in_window = track.last_output_at.is_some_and(|prev| now - prev <= hold);
                let raw_span = match track.last_output_at {
                    Some(prev) if in_window => (now - prev).max(0.5),
                    _ => dt.max(min_span),
                };
                let candidate_rate = delta_f / raw_span;
                if delta_f > BATCH_FLUSH_TOKENS {
                    let batch_secs = (delta_f / BATCH_FLUSH_BASE_RATE).clamp(hold, MAX_BATCH_SECS.max(hold));
                    let rate = delta_f / batch_secs;
                    track.holds.push((rate, now + hold, false));
                    track.last_rate = rate;
                } else if in_window
                    && track.last_rate > 0.0
                    && candidate_rate >= track.last_rate * 0.5
                    && candidate_rate <= track.last_rate * 2.0
                {
                    track.holds.pop();
                    track.holds.push((candidate_rate, now + hold, true));
                    track.last_rate = candidate_rate;
                } else {
                    track.holds.push((delta_f / hold, now + hold, false));
                    track.last_rate = candidate_rate;
                }
                track.last_output_at = Some(now);
            }
        }

        self.last_read_at = Some(now);
        self.last_increase.retain(|_, &mut t| now >= t && now - t <= RECENT_ACTIVE_SECS);
        self.snapshot(now)
    }

    fn reset_baseline(&mut self, now: f64, tool_outputs: BTreeMap<String, i64>) {
        self.last_read_at = Some(now);
        for (tool, raw_v) in tool_outputs {
            self.tools.insert(
                tool,
                ToolTrack { last_total: raw_v.max(0), last_output_at: None, last_rate: 0.0, holds: Vec::new() },
            );
        }
    }

    /// Seeds a persisted previous reading (for one-shot SwiftBar plugin runs; `R13-6`) so the next `record()`
    /// computes real output rate and recent active tools across separate process invocations.
    pub fn seed_baseline(&mut self, day: &str, at: f64, tool_outputs: BTreeMap<String, i64>) {
        if !at.is_finite() || day.is_empty() {
            return;
        }
        self.day = day.to_string();
        self.clear();
        self.reset_baseline(at, tool_outputs);
    }

    /// Exports the current day, timestamp, and per-tool cumulative output totals for persistence (`R13-6`).
    pub fn export_baseline(&self) -> Option<(&str, f64, BTreeMap<String, i64>)> {
        let at = self.last_read_at?;
        if self.day.is_empty() || !at.is_finite() {
            return None;
        }
        let outputs = self.tools.iter().map(|(k, v)| (k.clone(), v.last_total)).collect();
        Some((&self.day, at, outputs))
    }

    /// Returns the active step-held output rate & 60-second recently active tools at `now`.
    pub fn snapshot(&self, now: f64) -> RateSnapshot {
        let mut recent_tools: Vec<String> = self
            .last_increase
            .iter()
            .filter(|(_, t)| now.is_finite() && now >= **t && now - **t <= RECENT_ACTIVE_SECS)
            .map(|(k, _)| k.clone())
            .collect();
        recent_tools.sort();

        if !now.is_finite() {
            return RateSnapshot { output_rate: 0.0, tool_rates: BTreeMap::new(), recent_tools };
        }

        let mut total_rate = 0.0;
        let mut tool_rates = BTreeMap::new();
        for (tool, track) in &self.tools {
            let active: f64 = track.holds.iter().filter(|&&(_, exp, _)| now < exp).map(|&(r, _, _)| r).sum();
            if active > 0.0 {
                total_rate += active;
                let rounded = round1(active);
                if rounded > 0.0 {
                    tool_rates.insert(tool.clone(), rounded);
                }
            }
        }
        RateSnapshot { output_rate: round1(total_rate), tool_rates, recent_tools }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(pairs: &[(&str, i64)]) -> BTreeMap<String, i64> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
    }

    #[test]
    fn steady_output_measures_accurate_rate_and_first_burst_appears_immediately() {
        let mut win = RateWindow::new();
        let s0 = win.record(100.0, "2026-12-03", tools(&[("claude", 1000), ("codex", 500)]));
        assert_eq!(s0.output_rate, 0.0);
        assert!(s0.recent_tools.is_empty(), "initial read must not mark prior daily usage as currently active");

        // First burst after silence at 2s cadence (hold = 5.5s): appears immediately on the next reading.
        let s1 = win.record(102.0, "2026-12-03", tools(&[("claude", 1200), ("codex", 600)]));
        assert!((s1.output_rate - round1(300.0 / 5.5)).abs() < 0.2, "got {}", s1.output_rate);
        assert_eq!(s1.recent_tools, vec!["claude", "codex"]);

        // Continuous steady output (200 tok/2s = 100 tok/s claude, 100 tok/2s = 50 tok/s codex) -> exact 150 tok/s.
        let s2 = win.record(104.0, "2026-12-03", tools(&[("claude", 1400), ("codex", 700)]));
        assert_eq!(s2.output_rate, 150.0);
        assert_eq!(s2.tool_rates.get("claude"), Some(&100.0));
        assert_eq!(s2.tool_rates.get("codex"), Some(&50.0));

        let s3 = win.record(106.0, "2026-12-03", tools(&[("claude", 1600), ("codex", 800)]));
        assert_eq!(s3.output_rate, 150.0);
    }

    #[test]
    fn stops_and_returns_to_zero_within_hold_duration() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-03", tools(&[("claude", 0)]));
        let burst = win.record(2.0, "2026-12-03", tools(&[("claude", 400)]));
        assert!(burst.output_rate > 0.0);
        // At 2s cadence, hold = max(5.0, 2*2 + 1.5) = 5.5s -> active at t=7.0, expired to 0 by t=7.6 (< 6s after t=2.0).
        assert!(win.record(4.0, "2026-12-03", tools(&[("claude", 400)])).output_rate > 0.0);
        assert!(win.record(6.0, "2026-12-03", tools(&[("claude", 400)])).output_rate > 0.0);
        let done = win.record(8.0, "2026-12-03", tools(&[("claude", 400)]));
        assert_eq!(done.output_rate, 0.0);
        assert!(done.tool_rates.is_empty());
        // Still recently active within 60s.
        assert_eq!(done.recent_tools, vec!["claude"]);
        // Past 60s, no longer recently active.
        let idle = win.record(63.0, "2026-12-03", tools(&[("claude", 400)]));
        assert!(idle.recent_tools.is_empty());
    }

    #[test]
    fn large_batch_flush_is_capped_instead_of_spiking_to_thousands() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-03", tools(&[("claude", 0)]));
        win.record(2.0, "2026-12-03", tools(&[("claude", 200)]));
        let flush = win.record(4.0, "2026-12-03", tools(&[("claude", 15_200)]));
        assert!(flush.output_rate >= 200.0 && flush.output_rate <= 300.0, "got {}", flush.output_rate);
        // Returns to 0 after hold duration (5.5s).
        assert_eq!(win.snapshot(10.0).output_rate, 0.0);
    }

    #[test]
    fn slow_five_second_cadence_holds_across_skipped_beat() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-03", tools(&[("claude", 0)]));
        win.record(5.0, "2026-12-03", tools(&[("claude", 100)]));
        let steady = win.record(10.0, "2026-12-03", tools(&[("claude", 200)]));
        assert_eq!(steady.output_rate, 20.0);
        // Hold = 2*5 + 1.5 = 11.5s: still holds 20.0 at t=20.0 (skipped 15s beat).
        assert_eq!(win.snapshot(20.0).output_rate, 20.0);
        assert_eq!(win.snapshot(22.0).output_rate, 0.0);
    }

    #[test]
    fn midnight_day_change_resets_window() {
        let mut win = RateWindow::new();
        win.record(100.0, "2026-12-03", tools(&[("claude", 1000)]));
        let active = win.record(102.0, "2026-12-03", tools(&[("claude", 1400)]));
        assert!(active.output_rate > 0.0);

        let next_day = win.record(104.0, "2026-12-04", tools(&[("claude", 50)]));
        assert_eq!(next_day.output_rate, 0.0);
        assert!(next_day.recent_tools.is_empty());
    }

    #[test]
    fn cumulative_decrease_does_not_produce_rate_spike() {
        let mut win = RateWindow::new();
        win.record(100.0, "2026-12-03", tools(&[("claude", 5000)]));
        win.record(102.0, "2026-12-03", tools(&[("claude", 5400)]));
        // Log file pruned: cumulative drops from 5400 to 1000.
        let dropped = win.record(104.0, "2026-12-03", tools(&[("claude", 1000)]));
        assert_eq!(dropped.output_rate, 0.0);
        assert!(dropped.tool_rates.is_empty());

        // Subsequent real increase computes normally from the new 1000 baseline.
        win.record(106.0, "2026-12-03", tools(&[("claude", 1200)]));
        let recovered = win.record(108.0, "2026-12-03", tools(&[("claude", 1400)]));
        assert_eq!(recovered.output_rate, 100.0);
    }

    #[test]
    fn small_burst_followed_by_large_burst_spreads_over_hold_instead_of_overstating() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-05", tools(&[("claude", 0)]));
        // Small 100-token flush at t=2, then 2,000-token reply at t=4 (20x jump -> must NOT report 2000/2 = 1000 tok/s).
        let small = win.record(2.0, "2026-12-05", tools(&[("claude", 100)]));
        assert!((small.output_rate - round1(100.0 / 5.5)).abs() < 0.2, "got {}", small.output_rate);

        let large = win.record(4.0, "2026-12-05", tools(&[("claude", 2_100)]));
        assert!(
            large.output_rate >= 300.0 && large.output_rate <= 420.0,
            "2000-token reply after 100-token tick should spread over 5.5s hold (~364), got {}",
            large.output_rate
        );

        // If another 2,000-token tick follows 2s later (sustained 1000 tok/s stream), then exact interval rate applies.
        let sustained = win.record(6.0, "2026-12-05", tools(&[("claude", 4_100)]));
        assert!(sustained.output_rate >= 1000.0 && sustained.output_rate <= 1025.0, "got {}", sustained.output_rate);
    }

    #[test]
    fn large_burst_followed_by_small_burst_preserves_large_hold_duration() {
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-05", tools(&[("claude", 0)]));
        // 100 at t=2, 2,000 at t=4, then 100 at t=6 (LIVE-RATE-3): the 2,000 burst must NOT be truncated at t=6.
        win.record(2.0, "2026-12-05", tools(&[("claude", 100)]));
        win.record(4.0, "2026-12-05", tools(&[("claude", 2_100)]));
        let after_small = win.record(6.0, "2026-12-05", tools(&[("claude", 2_200)]));
        assert!(
            after_small.output_rate >= 350.0 && after_small.output_rate <= 420.0,
            "2000-token burst should remain active after trailing 100-token tick, got {}",
            after_small.output_rate
        );
        // Still holds ~382 tok/s at t=8.5 (within 5.5s of t=4.0), drops to ~18.2 at t=10.0, and 0 by t=12.0.
        let at_8_5 = win.snapshot(8.5);
        assert!(at_8_5.output_rate >= 350.0 && at_8_5.output_rate <= 410.0, "got {}", at_8_5.output_rate);
        let at_10 = win.snapshot(10.0);
        assert!(at_10.output_rate > 10.0 && at_10.output_rate < 30.0, "got {}", at_10.output_rate);
        assert_eq!(win.snapshot(12.0).output_rate, 0.0);
    }

    #[test]
    fn batch_flush_at_30s_and_60s_intervals_does_not_panic() {
        // R13-1: normal heartbeat reads every 30s (hold = 61.5s) or 60s on battery (hold = 121.5s).
        // A >3,000-token batch must never panic in f64::clamp when hold > MAX_BATCH_SECS (60s).
        let mut win30 = RateWindow::new();
        win30.record(0.0, "2026-12-06", tools(&[("claude", 0)]));
        win30.record(30.0, "2026-12-06", tools(&[("claude", 2_000)]));
        let s30 = win30.record(60.0, "2026-12-06", tools(&[("claude", 6_000)]));
        assert!(s30.output_rate > 0.0 && s30.output_rate <= round1(4_000.0 / 61.5) + 40.0, "got {}", s30.output_rate);

        let mut win60 = RateWindow::new();
        win60.record(0.0, "2026-12-06", tools(&[("claude", 0)]));
        win60.record(60.0, "2026-12-06", tools(&[("claude", 2_000)]));
        let s60 = win60.record(120.0, "2026-12-06", tools(&[("claude", 6_000)]));
        assert!(s60.output_rate > 0.0 && s60.output_rate <= round1(4_000.0 / 121.5) + 25.0, "got {}", s60.output_rate);
    }

    #[test]
    fn tool_appearing_or_disappearing_mid_day_does_not_spike_or_zero_siblings() {
        // R13-2: {claude: 1000} -> {claude: 1000, cursor: 50000} must NOT treat cursor's 50,000 as a live burst.
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-06", tools(&[("claude", 1_000)]));
        let added = win.record(2.0, "2026-12-06", tools(&[("claude", 1_000), ("cursor", 50_000)]));
        assert_eq!(added.output_rate, 0.0);
        assert!(added.recent_tools.is_empty(), "new tool baseline must not mark recent activity");

        // Subsequent real increase on both tools works normally.
        win.record(4.0, "2026-12-06", tools(&[("claude", 1_200), ("cursor", 50_200)]));
        let steady = win.record(6.0, "2026-12-06", tools(&[("claude", 1_400), ("cursor", 50_400)]));
        assert_eq!(steady.tool_rates.get("claude"), Some(&100.0));
        assert_eq!(steady.tool_rates.get("cursor"), Some(&100.0));

        // Disappearing tool only removes itself without zeroing claude's ongoing stream.
        let dropped = win.record(8.0, "2026-12-06", tools(&[("claude", 1_600)]));
        assert_eq!(dropped.tool_rates.get("claude"), Some(&100.0));
        assert!(!dropped.tool_rates.contains_key("cursor"));
    }

    #[test]
    fn steady_output_under_jitter_and_skipped_beat_stays_exact_without_double_counting() {
        // R13-7: 200 tok/s steady with a late 4.3s tick must stay at 200 tok/s (not spike to 356).
        let mut win = RateWindow::new();
        win.record(0.0, "2026-12-06", tools(&[("claude", 0)]));
        win.record(2.0, "2026-12-06", tools(&[("claude", 400)]));
        assert_eq!(win.record(4.0, "2026-12-06", tools(&[("claude", 800)])).output_rate, 200.0);
        let late = win.record(8.3, "2026-12-06", tools(&[("claude", 1_660)]));
        assert_eq!(late.output_rate, 200.0, "late 4.3s tick at steady 200 tok/s must stay exact");
        // Followed by 3.2s then 0.9s ticks at steady 200 tok/s: never spikes to 433.
        assert_eq!(win.record(11.5, "2026-12-06", tools(&[("claude", 2_300)])).output_rate, 200.0);
        assert_eq!(win.record(12.4, "2026-12-06", tools(&[("claude", 2_480)])).output_rate, 200.0);

        // 5s cadence with one skipped beat (dt = 10s <= hold 11.5s) stays at 200 tok/s (not 384).
        let mut win5 = RateWindow::new();
        win5.record(0.0, "2026-12-06", tools(&[("claude", 0)]));
        win5.record(5.0, "2026-12-06", tools(&[("claude", 1_000)]));
        assert_eq!(win5.record(10.0, "2026-12-06", tools(&[("claude", 2_000)])).output_rate, 200.0);
        assert_eq!(win5.record(20.0, "2026-12-06", tools(&[("claude", 4_000)])).output_rate, 200.0);
    }

    #[test]
    fn persisted_baseline_computes_rate_and_recent_tools_across_one_shot_runs() {
        // R13-6: SwiftBar spawns a new Reporter on each refresh; seeding the saved baseline lets it report real speed.
        let mut run1 = RateWindow::new();
        run1.record(100.0, "2026-12-06", tools(&[("magpie", 1_000)]));
        let (day, at, outputs) = run1.export_baseline().expect("baseline");

        let mut run2 = RateWindow::new();
        run2.seed_baseline(day, at, outputs);
        let snap = run2.record(130.0, "2026-12-06", tools(&[("magpie", 2_230)]));
        assert!(
            snap.output_rate > 0.0,
            "expected positive rate across one-shot SwiftBar runs, got {}",
            snap.output_rate
        );
        assert_eq!(snap.recent_tools, vec!["magpie"]);
    }
}
