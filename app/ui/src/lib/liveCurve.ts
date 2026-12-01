// Shared live-curve math used by both the pinned panel (LiveChart) and the web stage (StageLiveChart), so both views
// build the exact same time grid, smoothed rate series, linear/log scale decision, Y-axis easing, and tool lines.
import type { Point } from './chart';
import { toolColour } from './colors';
import { nice, type LiveFeed, type Sample } from './live';
import { LINE, type ToolLine } from './liveLines';

/** Integer-second time grid covering `[start, end]`, plus optional `aheadSec` whole seconds past `ceil(end)` for smooth
 *  between-reading flow on the web stage (strictly uniform 1000ms steps when `aheadSec > 0` so no fractional sliver
 *  kinks the curve). */
export function buildTimeGrid(start: number, end: number, aheadSec = 0): number[] {
  const times: number[] = [];
  const first = Math.floor(start / 1000) * 1000;
  if (aheadSec > 0) {
    const stop = Math.ceil(end / 1000) * 1000 + aheadSec * 1000;
    for (let t = first; t <= stop; t += 1000) times.push(t);
    return times;
  }
  for (let t = first; t < end; t += 1000) times.push(t);
  times.push(end);
  return times;
}

export interface RateEvaluation {
  totals: number[];
  toolRates: { id: string; values: number[] }[];
  highest: number;
}

/** Evaluates smoothed total and per-tool output rates across `times`, returning the visible peak (excluding `aheadSec`
 *  lookahead tail points). */
export function evaluateRates(feed: LiveFeed, times: number[], ids: string[], aheadSec = 0): RateEvaluation {
  const totals = feed.smoothRates(times);
  const toolRates = ids.map((id) => ({ id, values: feed.smoothRates(times, id) }));
  const visibleEnd = Math.max(0, totals.length - aheadSec);
  let highest = 0;
  for (let i = 0; i < visibleEnd; i++) {
    if (totals[i] > highest) highest = totals[i];
  }
  return { totals, toolRates, highest };
}

/** Round ceiling over `highest` with `LINE.headroom` breathing room. */
export function targetRateCeiling(highest: number, floor = 4): number {
  return nice(Math.max(floor, highest * LINE.headroom));
}

/** Sticky Y-axis ceiling: while winding down after a turn ends, the ceiling only rises and NEVER shrinks as an earlier
 *  taller peak scrolls off the left edge (eliminating sudden amplitude jumps). During a long active session where the
 *  visible peak has stayed well below the locked ceiling (`< 0.55 * prev`) for `>= 8s`, it gently recovers so steady
 *  active output doesn't stay glued to the bottom forever (`LIVE-HOLD-2`). Once flat (`highest <= 0.05`), resets to `floor`. */
export function stickyRateCeiling(
  prev: number,
  highest: number,
  floor = 4,
  active = false,
  lowMs = 0,
  dtMs = 0,
): number {
  if (highest <= 0.05) return floor;
  const needed = targetRateCeiling(highest, floor);
  if (needed >= prev) return needed;
  if (active && lowMs >= 8_000 && needed < prev * 0.55 && dtMs > 0) {
    const k = 1 - Math.exp(-Math.min(250, dtMs) / 6_000);
    return Math.max(needed, prev + (needed - prev) * k);
  }
  return prev;
}

/** Frame-rate independent exponential easing toward `target`, never dipping under `highest * 1.04`. */
export function easeCeiling(shown: number, target: number, highest: number, dtMs: number, still: boolean, tauMs = 120): number {
  if (still) return target;
  const next = Math.max(highest * 1.04, shown + (target - shown) * (1 - Math.exp(-Math.min(250, Math.max(0, dtMs)) / tauMs)));
  return Math.abs(target - next) < target * 0.002 ? target : next;
}

/** Whether a chart with multiple active tools should switch to a log scale (20x spread to enter, < 10x to leave).
 *  Crucially, only tools that *actually added* tokens/output inside the current window `[base, newest]` are compared:
 *  a previously finished tool's tiny decaying tail from before the window never tricks the chart into log scale. */
export function shouldUseLogScale(
  feed: LiveFeed,
  times: number[],
  ids: string[],
  base: Sample | undefined,
  newest: Sample | undefined,
  rating: boolean,
  wasLog: boolean,
): boolean {
  if (!base || !newest || ids.length < 2) return false;
  const activeIds = ids.filter((id) =>
    rating
      ? (newest.outputs?.[id] ?? 0) - (base.outputs?.[id] ?? 0) > 0.5
      : (newest.parts[id] ?? 0) - (base.parts[id] ?? 0) > 0.5,
  );
  if (activeIds.length < 2) return false;
  const amounts = rating
    ? activeIds.map((id) => Math.max(0, ...feed.rateSeries(times, id).map((r) => r ?? 0))).filter((r) => r > 0)
    : activeIds.map((id) => (newest.parts[id] ?? 0) - (base.parts[id] ?? 0)).filter((a) => a > 0);
  const spread = amounts.length > 1 ? Math.max(...amounts) / Math.min(...amounts) : 1;
  if (!wasLog && spread >= 20) return true;
  if (wasLog && spread < 10) return false;
  return wasLog;
}

/** Maps a value to `[0, 1]` along the linear or log plot axis. */
export function axisShare(value: number, lo: number, height: number, log: boolean, floor: number): number {
  const above = Math.max(0, value - lo);
  return log ? Math.log1p(above / floor) / Math.log1p(height / floor) : above / height;
}

/** Builds the `ToolLine[]` array expected by `drawLines()` (`liveLines.ts`) from per-tool point series and running state. */
export function buildToolLines(
  series: { id: string; points: Point[] }[],
  dark: boolean,
  runningSet: ReadonlySet<string>,
  startedAt: (id: string) => number | undefined,
  xOf: (at: number) => number,
): ToolLine[] {
  return series.map((tool) => {
    const began = startedAt(tool.id);
    return {
      ...tool,
      colour: toolColour(tool.id, dark),
      running: runningSet.has(tool.id),
      startedX: began !== undefined ? xOf(began) : undefined,
    };
  });
}
