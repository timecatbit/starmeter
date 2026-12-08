// Shared live-curve math used by both the pinned panel (LiveChart) and the web stage (StageLiveChart), so both views
// build the exact same time grid, smoothed rate series, linear Y-axis easing, and tool lines.
import type { Point } from './chart';
import { toolColour } from './colors';
import { nice, type LiveFeed } from './live';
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
 *  visible peak has stayed well below the locked ceiling (`< 0.55 * prev`) for `>= 8s`, it steps cleanly once to the
 *  new round `nice()` ceiling (never returning unrounded intermediate floats that would make Y-axis tick labels flash
 *  every frame), while `easeCeiling` / `shown` glides the plotted curve smoothly (`LIVE-HOLD-2`). Once flat
 *  (`highest <= 0.05`), resets to `floor`. */
export function stickyRateCeiling(
  prev: number,
  highest: number,
  floor = 4,
  active = false,
  lowMs = 0,
  _dtMs = 0,
): number {
  if (highest <= 0.05) return floor;
  const needed = targetRateCeiling(highest, floor);
  if (needed >= prev) return needed;
  if (active && lowMs >= 8_000 && needed < prev * 0.55) {
    return needed;
  }
  return prev;
}

/** Frame-rate independent exponential easing toward `target`, never dipping under `highest * 1.04`.
 *  Rises snappily (`120ms`) so new peaks never clip, and eases down gently (`600ms`) when recovering in long sessions. */
export function easeCeiling(shown: number, target: number, highest: number, dtMs: number, still: boolean, tauMs?: number): number {
  if (still) return target;
  const tau = tauMs ?? (target < shown ? 600 : 120);
  const next = Math.max(highest * 1.04, shown + (target - shown) * (1 - Math.exp(-Math.min(250, Math.max(0, dtMs)) / tau)));
  return Math.abs(target - next) < target * 0.002 ? target : next;
}

/** Deterministic per-device colour for Hub fleet live curves (well-separated hues in dark and light themes). */
export function deviceColour(id: string, dark: boolean): string {
  let hash = 0;
  for (const ch of id) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
  const hue = (Math.imul(hash, 137) >>> 0) % 360;
  return dark ? `hsl(${hue}, 69%, 74%)` : `hsl(${hue}, 56%, 40%)`;
}

/** Generic live-chart data source accepted by `StageLiveChart` so single-machine web stage and Hub live share one chart. */
export interface LiveChartSource {
  feed: LiveFeed;
  version: number;
  working: boolean;
  ready(): boolean;
  names: Map<string, string>;
  runningIds: Set<string>;
  runningStarted?: Map<string, number>;
  /** Extra series IDs to include in the legend/plot before they have non-zero output (e.g. online live devices). */
  extraIds?: Iterable<string>;
  /** Optional predicate filtering which series IDs appear as sub-lines & legend items (e.g. hiding `__total__` or non-live devices). */
  legendFilter?: (id: string) => boolean;
  /** When set (e.g. a 1-device Hub fleet), draw only the total line and label it with this single name (`HUB-UX-02`). */
  singleSeriesLabel?: string;
  /** Optional custom colour resolver per series ID (defaults to `toolColour`). */
  colour?: (id: string, dark: boolean) => string;
  /** Recent landing events triggering drop/ripple/spark feedback on the curve tip. */
  landings?: { id: string; tokens: number; at: number }[];
}

/** Builds the `ToolLine[]` array expected by `drawLines()` (`liveLines.ts`) from per-tool point series and running state. */
export function buildToolLines(
  series: { id: string; points: Point[] }[],
  dark: boolean,
  runningSet: ReadonlySet<string>,
  startedAt: (id: string) => number | undefined,
  xOf: (at: number) => number,
  colourOf: (id: string, dark: boolean) => string = toolColour,
): ToolLine[] {
  return series.map((tool) => {
    const began = startedAt(tool.id);
    return {
      ...tool,
      colour: colourOf(tool.id, dark),
      running: runningSet.has(tool.id),
      startedX: began !== undefined ? xOf(began) : undefined,
    };
  });
}
