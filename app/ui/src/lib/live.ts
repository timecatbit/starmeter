// Pinned, the panel is watched while the user works, so the chart zooms in on now: what Summary's tools added in the
// last minute, read every couple of seconds. The feed keeps the readings; LiveChart.svelte draws them.
import { summaryPart } from './format';
import type { Dashboard, LiveReading } from './types';

/** Two live readings further apart than this are either side of a gap (a page out of sight, the computer out of reach):
 *  what was added between them happened at no moment the line knows. */
export const GAP = 15_000;
/** Max step for normal low-frequency background standby recordings (`RECENT_IDLE = 30s` + 15s jitter): anything longer
 *  (or explicitly marked `gap: true`) is a real sleep/offline gap (`LIVE-IDLE-HISTORY-1`). */
export const IDLE_GAP = 45_000;
/** Step-hold baseline window for instantaneous output Token/s: each reading's newly added output spreads evenly over
 *  the following hold duration (`max(5s, 2 * interval + 1.5s)` — 5.5s at 2s live reads, 11.5s at 5s refresh; `LIVE-RATE-1`
 *  / `LIVE-HOLD-1`), while `markStopped` still glides stopped sessions smoothly to 0 in ~1.5s. */
export const RATE_HOLD = 5_000;
export const RATE_TAU = RATE_HOLD;
/** Single-tick output jump above which we know a multi-second thinking/generation turn flushed in one write rather
 *  than streaming within a 2s poll; spread across up to `LiveFeed.window` (60s) preserving exact total tokens. */
const BATCH_FLUSH_TOKENS = 3_000;
const BATCH_FLUSH_BASE_RATE = 250;
export const EASE = 15_000;
const ATTACK_TAU = 150;
const RELEASE_TAU = 800;
/** Faster glide-down when a tracked session stops (raw drops to 0), so stopped curves settle in ~1.5s while active
 *  waves keep rounded, organic hills instead of jagged sawtooth spikes. */
const STOP_RELEASE_TAU = 350;
const SMOOTH_STEP = 500;
const SMOOTH_PASSES = 3;
const RATE_FLOOR = 0.05;

/** `values` at `times` (rising) eased twice over (two exponential moving averages in a row, each over `tau`): a step
 *  becomes an S, flat where it starts and where it ends. Eased once, a step still began with a corner (the user: 图的曲线
 *  有时候还是有直角). Nulls are none yet, and say 0 until the first value. */
export function easeTwice(times: number[], values: (number | null)[], tau: number): number[] {
  const out: number[] = [];
  let first: number | null = null, second: number | null = null, previous = times[0] ?? 0;
  for (let i = 0; i < times.length; i++) {
    const v = values[i];
    if (v !== null && v !== undefined) {
      const k = 1 - Math.exp(-Math.max(0, times[i] - previous) / tau);
      first = first === null ? v : first + (v - first) * k;
      second = second === null ? first : second + (first - second) * k;
      previous = times[i];
    }
    out.push(second ?? 0);
  }
  return out;
}

/** Instant-onset live rate smoother (PERF-10): fast attack on rising rates (65% at t=0, rounded crest by t=1–2s) +
 *  responsive release that follows the exponential decay smoothly, followed by two zero-phase interior smoothing passes
 *  so the trailing curve has no sharp corners (用户：曲线有时还有直角): requests landing one after another would
 *  otherwise draw a staircase. The passes leave the end alone, so the curve's end is still the rate the figure says. */
function smoothLive(times: number[], values: (number | null)[]): number[] {
  const n = times.length;
  const out = new Array<number>(n);
  let cur: number | null = null, previous = times[0] ?? 0;
  for (let i = 0; i < n; i++) {
    const v = values[i];
    if (v !== null && v !== undefined) {
      if (cur === null) {
        cur = v;
      } else {
        const dt = Math.max(0, times[i] - previous);
        if (dt > 0) {
          const tau: number = v >= cur ? ATTACK_TAU : v === 0 ? STOP_RELEASE_TAU : RELEASE_TAU;
          const k: number = 1 - Math.exp(-dt / tau);
          cur = cur + (v - cur) * k;
        }
      }
      previous = times[i];
    }
    out[i] = cur !== null && cur >= RATE_FLOOR ? cur : 0;
  }
  if (n >= 3) {
    // Three zero-phase binomial passes on a strictly uniform 1s grid round impulse crests and valleys into rolling
    // hills without introducing any tail shelf/cliff distortion.
    let src = out;
    let dst = new Array<number>(n);
    for (let pass = 0; pass < SMOOTH_PASSES; pass++) {
      dst[0] = src[0];
      dst[n - 1] = src[n - 1];
      for (let i = 1; i < n - 1; i++) dst[i] = 0.25 * src[i - 1] + 0.5 * src[i] + 0.25 * src[i + 1];
      [src, dst] = [dst, src];
    }
    for (let i = 0; i < n; i++) if (src[i] < RATE_FLOOR) src[i] = 0;
    return src;
  }
  return out;
}

/** A reading: Summary's tokens (cache reads included, as the line and the cards count them), the output tokens the
 *  models generated, the cost, and each source's tokens and output tokens (a line of its own for each tool). `cut`: a
 *  reading not comparable with the one before (a gap, a new range): the line stood still there, and what comes after
 *  is never spread back over it. */
export interface Sample { at: number; total: number; output: number; cost: number; parts: Record<string, number>; outputs: Record<string, number>; cut?: boolean; coarse?: boolean; updated?: string[] }

/** One of the computer's last minutes (a kept reading) as a dashboard: the tools of `template` (the latest figures, for
 *  their names and shares), each with that moment's own figures, and a gateway's part only where that reading had one
 *  (STAGE-12: a gateway that came or went within the minutes took the latest reading's part into every older one). */
export function readingDashboard(template: Dashboard, reading: LiveReading): Dashboard {
  const kept = new Map(reading.providers.map((p) => [p.id, p]));
  return { ...template, date: reading.date, rangeKey: reading.rangeKey, deviceScope: reading.deviceScope ?? template.deviceScope, providers: template.providers.map((p) => {
    const then = kept.get(p.id);
    if (!then) return { ...p, available: false };
    const counted = then.counted ? { requests: 0, history: [], ...p.counted, ...then.counted, cost: then.counted.cost ?? null } : undefined;
    return { ...p, available: then.available ?? p.available, summaryIncluded: then.summaryIncluded ?? p.summaryIncluded,
      tokens: then.tokens ?? 0, output: then.output ?? 0, cost: then.cost ?? null, counted } as Dashboard['providers'][number];
  }) } as Dashboard;
}
export type Part = { tokens: number; output: number; cost: number };

export class LiveFeed {
  /** The window on screen: always the last minute, so the line flows at one steady speed and the rate reads true. */
  static readonly window = 60_000;
  samples: Sample[] = [];
  /** How far back the readings are kept: two windows for the panel's minute; a phone's live view draws five minutes. */
  history = 2 * LiveFeed.window;
  started = Date.now();
  /** How far back a change is spread (0 by default: no retroactive smearing of past samples). */
  spread = 0;
  /** Step-hold baseline duration (ms) for Token/s: 5s for live reads, 30s for SwiftBar's slow plugin cadence. */
  rateTau = RATE_TAU;
  /** User-chosen polling cadence in ms (`pinInterval * 1000`, 1–5s): effective hold is at least `2 * intervalMs + 1.5s`
   *  so 5s refresh with writeback jitter or a single skipped beat never flashes 0 during continuous output (`LIVE-HOLD-1`). */
  intervalMs = 2_000;
  /** The pinning zoom plays once per pin, not each time the homepage comes back. */
  zoomed = false;
  private rangeKey: string | null = null;
  private deviceScope: string | undefined = undefined;
  /** The line carries on from the trend instead of starting at zero: it begins at the trend's newest point (this hour
   *  so far for today, today so far for a range of days) and rises by what Summary adds. Fixed when a line begins, so a
   *  later hour doesn't drop the line back down. */
  offset = 0;

  /** The trend's newest point: the last bucket of the counted sources, as the chart draws it. */
  static latest(dashboard: Dashboard): number {
    const n = dashboard.dates.length, parts = dashboard.providers.map(summaryPart).filter((p) => p !== null);
    if (!n) return parts.filter((p) => p!.available).reduce((s, p) => s + p!.tokens, 0);
    return parts.reduce((s, p) => s + Math.max(0, p!.history[n - 1] ?? 0), 0);
  }

  value(sample: Sample) { return sample.total + this.offset; }

  // Each source's tokens, output and cost as the line counts them: the raw reading plus a shift that keeps the line
  // continuous. Only a reading comparable with the one before it (the same range, the same sources, none counting
  // less) adds to the line. Anything else is not usage and adds nothing: a range picked, a source arriving late (a new
  // range's figures come in source by source), a gateway taking over requests its client counted until then, a new day.
  // The line then stands where it was, and only its height on the axis lines up again with the trend's newest point.
  private raw = new Map<string, Part>();
  private shifts = new Map<string, Part>();
  private shifted = new Map<string, Part>();
  /** Explicit session-stop timestamps per tool id ('' for total): once a tracked session stops, raw rate drops to 0
   *  so the curve glides cleanly to 0 in ~1.5s instead of decaying for 40–120s. */
  private stops = new Map<string, number[]>();
  /** Anchor timestamp of the current coalescing bucket in `keep()` so staggered multi-device streams never slide-collapse. */
  private lastBucketAt = -Infinity;

  markStopped(at: number, id?: string) {
    const key = id ?? '';
    const list = this.stops.get(key) ?? [];
    if (list.length && at <= list[list.length - 1]) return;
    list.push(at);
    this.stops.set(key, list.filter((t) => at - t <= this.history));
  }

  /** Re-anchors a single source on its next reading (e.g., after a Hub device reconnects) without cutting sibling sources. */
  resetSource(id: string) {
    this.raw.delete(id);
  }

  /** `fresh`: a reading after a long gap (a phone's page out of sight, the computer out of reach): what was added while
   *  nobody looked happened at no moment the line knows, so it adds nothing, as a new range doesn't. `coarse`: a normal
   *  low-frequency standby reading (e.g. 30s idle recording), whose cumulative delta IS preserved without inventing a
   *  short-tau instantaneous spike (`LIVE-IDLE-HISTORY-1`). */
  add(dashboard: Dashboard, at = Date.now(), fresh = false, coarse = false) {
    const raw = new Map<string, Part>();
    for (const p of dashboard.providers) {
      const part = summaryPart(p);
      if (!part || !p.available) continue;
      // Output as Summary counts it: a source a gateway partly logged adds only what was not logged there, as the engine
      // matched it (a share of the card's output by tokens fell when a long prompt with a short answer went through the
      // gateway, and the reading read as not comparable: the request vanished from the line).
      const output = p.counted ? p.counted.output ?? p.output * (p.tokens > 0 ? p.counted.tokens / p.tokens : 0) : p.output;
      raw.set(p.id, { tokens: part.tokens, output, cost: part.cost ?? 0 });
    }
    // A reading with no source read yet (a range just picked, everything still loading) says nothing: it is let go
    // rather than taken as the line standing at zero.
    if (!raw.size) return;
    const newRange = dashboard.rangeKey !== this.rangeKey;
    const scope = dashboard.deviceScope ?? 'all';
    const newDevice = this.deviceScope !== undefined && scope !== this.deviceScope;
    this.rangeKey = dashboard.rangeKey;
    this.deviceScope = scope;
    const { sample, comparable } = this.addParts(at, raw, { fresh: fresh || newRange || newDevice, coarse });
    if (!comparable || this.samples.length === 1) this.offset = LiveFeed.latest(dashboard) - sample.total;
  }

  /** Feeds raw cumulative counters directly into `LiveFeed` (`HUB-CURVE-1`), sharing the exact shift/cut/continuity
   *  pipeline with `add()`. With `perSource: true` (Hub fleet & device live), new or midnight-rolled sources re-anchor
   *  independently without cutting sibling sources reporting asynchronously. */
  addParts(
    at: number,
    raw: Map<string, Part>,
    options: { fresh?: boolean; coarse?: boolean; perSource?: boolean } = {},
  ): { sample: Sample; comparable: boolean } {
    const { fresh = false, coarse = false, perSource = false } = options;
    const hadSamples = this.samples.length > 0;
    let comparable: boolean;
    if (perSource) {
      comparable = !fresh && this.raw.size > 0;
      const nextRaw = new Map(this.raw);
      const shifted = new Map(this.shifted);
      for (const [id, now] of raw) {
        const before = this.raw.get(id);
        const decreased = !!before && (now.tokens < before.tokens - 0.5 || now.output < before.output - 0.5 || now.cost < before.cost - 1e-9);
        if (fresh || !before || decreased) {
          const stood = this.shifted.get(id) ?? { tokens: 0, output: 0, cost: 0 };
          this.shifts.set(id, { tokens: stood.tokens - now.tokens, output: stood.output - now.output, cost: stood.cost - now.cost });
        }
        nextRaw.set(id, now);
        const by = this.shifts.get(id)!;
        shifted.set(id, { tokens: now.tokens + by.tokens, output: now.output + by.output, cost: now.cost + by.cost });
      }
      this.raw = nextRaw;
      this.shifted = shifted;
    } else {
      comparable = !fresh && this.raw.size > 0 && raw.size === this.raw.size && [...raw].every(([id, now]) => {
        const before = this.raw.get(id);
        return !!before && now.tokens >= before.tokens - 0.5 && now.output >= before.output - 0.5 && now.cost >= before.cost - 1e-9;
      });
      if (!comparable) {
        for (const [id, now] of raw) {
          const stood = this.shifted.get(id) ?? { tokens: 0, output: 0, cost: 0 };
          this.shifts.set(id, { tokens: stood.tokens - now.tokens, output: stood.output - now.output, cost: stood.cost - now.cost });
        }
      }
      // A source missing from this reading keeps where its line stood.
      const shifted = new Map(this.shifted);
      for (const [id, now] of raw) {
        const by = this.shifts.get(id)!;
        shifted.set(id, { tokens: now.tokens + by.tokens, output: now.output + by.output, cost: now.cost + by.cost });
      }
      this.raw = raw;
      this.shifted = shifted;
    }
    const sum = (key: keyof Part) => [...this.shifted.values()].reduce((s, part) => s + part[key], 0);
    const sample: Sample = { at, total: sum('tokens'), output: sum('output'), cost: sum('cost'),
      parts: Object.fromEntries([...this.shifted].map(([id, part]) => [id, part.tokens])),
      outputs: Object.fromEntries([...this.shifted].map(([id, part]) => [id, part.output])),
      ...(perSource ? { updated: [...raw.keys()] } : {}) };
    if ((!comparable || (perSource && fresh)) && hadSamples) sample.cut = true;
    else if (coarse && hadSamples) sample.coarse = true;
    this.keep(sample, at);
    return { sample, comparable };
  }

  /** The computer's last minutes, before the readings to come: each as a dashboard of `template`'s tools (on this
   *  clock: the computer's seconds less `skew`), preserving normal 30s idle standby readings (`<= IDLE_GAP`) as coarse
   *  while treating real sleeps/gaps (`reading.gap` or `> IDLE_GAP`) as cuts (`LIVE-IDLE-HISTORY-1`). */
  replay(template: Dashboard, history: LiveReading[], skew: number, gap: number): number {
    let last = this.samples.at(-1)?.at ?? 0;
    const maxIdle = Math.max(gap, IDLE_GAP);
    for (const reading of history) {
      const at = reading.at * 1000 - skew;
      if (at <= last + 1) continue;
      const dt = last > 0 ? at - last : 0;
      const isGap = !!reading.gap || (last > 0 && dt > maxIdle);
      const isCoarse = !isGap && last > 0 && (!!reading.idle || dt > gap);
      this.add(readingDashboard(template, reading), at, isGap, isCoarse);
      last = at;
    }
    return last;
  }

  private keep(sample: Sample, at: number) {
    // Merge into the tail sample only on identical/earlier timestamps (`<= prev.at + 0.5ms`) OR within a fixed 500ms
    // bucket anchored at `lastBucketAt` (never sliding forward!) when non-`perSource` or updating an overlapping source.
    // Disjoint `perSource` devices staggered by e.g. 350ms keep their own samples and exact timestamps.
    const prev = this.samples.at(-1);
    const overlappingSource = !prev?.updated || !sample.updated || prev.updated.some((id) => sample.updated!.includes(id));
    const sameOrEarlier = !!prev && at <= prev.at + 0.5;
    const inFixedBucket = !!prev && overlappingSource && Math.abs(at - this.lastBucketAt) < 500;
    if (prev && (sameOrEarlier || inFixedBucket)) {
      if (prev.cut) sample.cut = true;
      if (prev.coarse && sample.coarse) sample.coarse = true;
      else delete sample.coarse;
      if (prev.updated && sample.updated) {
        sample.updated = [...new Set([...prev.updated, ...sample.updated])];
      } else {
        delete sample.updated;
      }
      if (sample.at < prev.at) sample.at = prev.at;
      this.samples[this.samples.length - 1] = sample;
    } else {
      this.spreadOut(sample);
      this.samples.push(sample);
      this.lastBucketAt = sample.at;
    }
    const cutoffAt = Math.max(at, this.samples.at(-1)?.at ?? at);
    this.samples = this.samples.filter((s) => cutoffAt - s.at <= this.history);
    if (!this.samples.length) this.lastBucketAt = -Infinity;
  }

  /** The readings since the line last moved (within `spread`), raised evenly towards this one, which moved it; never
   *  back over a gap or a new range (a cut: the line stood still there, STAGE-13). */
  private spreadOut(sample: Sample) {
    const list = this.samples, last = list.at(-1);
    if (!this.spread || !last || sample.cut || same(last, sample) || sample.at <= last.at) return;
    let from = list.length - 1;
    while (from > 0 && !list[from].cut && same(list[from - 1], last) && sample.at - list[from - 1].at <= this.spread) from--;
    const anchor = list[from], length = sample.at - anchor.at;
    for (let i = from + 1; i < list.length; i++) list[i] = between(anchor, sample, (list[i].at - anchor.at) / length, list[i].at);
  }

  span() { return LiveFeed.window; }

  /** Effective step-hold window in ms: `max(rateTau, 2 * intervalMs + 1.5s)` (5.5s at 2s live cadence, 11.5s at 5s
   *  refresh, 30s for SwiftBar slow cadence), bridging polling jitter and a skipped beat without flashing 0 (`LIVE-RATE-1`, `LIVE-HOLD-1`). */
  effectiveHoldMs(): number {
    return Math.max(this.rateTau, this.intervalMs * 2 + 1_500);
  }

  /** Step-held output tokens a second over `effectiveHoldMs()`, responding immediately on new output, holding steady
   *  for continuous streams, and returning cleanly to 0 on `markStopped` or after the hold expires. */
  rate(now: number): number | null {
    if (!this.samples.length) return null;
    return this.rateAt(now) ?? 0;
  }

  /** Unsmoothed step-held output rate at a moment `at`; with a source, that source's own. */
  rateAt(at: number, id?: string): number | null {
    return this.rateSeries([at], id)[0] ?? null;
  }

  /** Smoothed rate series for plotting rounded hills on the live curve (whereas `rate(now)` reads `rateAt(now)` so
   *  the headline figure stays steady). Always evaluated on a strictly uniform 500ms grid with causal warmup on the
   *  left and `SMOOTH_PASSES` trailing steps on the right so no fractional sliver or boundary kink distorts the curve. */
  smoothRates(times: number[], id?: string): number[] {
    if (!times.length) return [];
    const warmSpan = Math.ceil((Math.max(ATTACK_TAU, RELEASE_TAU) * 8) / SMOOTH_STEP) * SMOOTH_STEP + SMOOTH_PASSES * SMOOTH_STEP;
    const first = times[0], last = times[times.length - 1];
    const startGrid = Math.floor(first / SMOOTH_STEP) * SMOOTH_STEP - warmSpan;
    const endGrid = Math.ceil(last / SMOOTH_STEP) * SMOOTH_STEP + SMOOTH_PASSES * SMOOTH_STEP;
    const grid: number[] = [];
    for (let at = startGrid; at <= endGrid; at += SMOOTH_STEP) grid.push(at);
    const smoothed = smoothLive(grid, this.rateSeries(grid, id));
    return times.map((at) => {
      const pos = (at - startGrid) / SMOOTH_STEP;
      const i = Math.floor(pos);
      const frac = pos - i;
      if (frac <= 1e-6 || i + 1 >= smoothed.length) return smoothed[Math.max(0, Math.min(smoothed.length - 1, i))];
      const a = smoothed[Math.max(0, i)], b = smoothed[i + 1];
      const v = a + (b - a) * frac;
      return v < RATE_FLOOR ? 0 : v;
    });
  }

  /** Step-held output rate at each of `times` (rising) in O(samples + times) (`LIVE-RATE-1`, `LIVE-HOLD-1`, `LIVE-MIX-1`):
   *  - Each reading's newly added output is held from `s.at` across `holdMs = max(5s, 2 * interval + 1.5s)` (5.5s at 2s
   *    cadence; 11.5s at 5s cadence): first burst after silence divides by `holdSec`, while continuous output divides by
   *    elapsed time since the previous output so steady streams read exact Token/s without overlap oscillation.
   *  - Large single-tick turn-end batch flushes (`> 3,000` output tokens in one poll) spread backward over
   *    `[max(s.at - batchMs, barrier), s.at]` (up to 60s at 250 tok/s base) plus a forward hold tail `[s.at, s.at + holdMs)`
   *    so even if `markStopped(s.at)` fires on the exact same poll, the turn stays visible on the curve without spiking.
   *  - Coarse 30s idle standby readings spread evenly across `[prevAt, s.at]` (`LIVE-IDLE-HISTORY-1`).
   *  - Per-tool `markStopped` truncates only that tool's forward hold cleanly without affecting sibling tools (`LIVE-MIX-1`). */
  rateSeries(times: number[], id?: string): (number | null)[] {
    const list = this.samples;
    if (!times.length) return [];
    if (!list.length) return times.map(() => null);
    if (id === undefined && !this.stops.has('')) {
      const toolIds = new Set<string>();
      for (const s of list) for (const key of Object.keys(s.outputs ?? {})) toolIds.add(key);
      if (toolIds.size > 0) {
        const perTool = [...toolIds].map((toolId) => this.rateSeries(times, toolId));
        return times.map((_, i) => {
          let any = false, sum = 0;
          for (const series of perTool) {
            const v = series[i];
            if (v !== null) { any = true; sum += v; }
          }
          if (!any) return null;
          return sum < RATE_FLOOR ? 0 : sum;
        });
      }
    }
    const output = (s: Sample) => (id === undefined ? s.output : s.outputs?.[id] ?? 0);
    const stopList = this.stops.get(id ?? '') ?? [];
    const holdMs = this.effectiveHoldMs(), holdSec = holdMs / 1000;
    const minSpanMs = Math.max(1_000, this.intervalMs * 0.75);
    const firstSampleAt = list[0].at;

    type Segment = { start: number; end: number; rate: number; intervalBased?: boolean };
    const segments: Segment[] = [];
    const batches: Segment[] = [];
    let prevAt = firstSampleAt;
    let prevOut = output(list[0]);
    let hasPrev = id === undefined || !list[0].updated || list[0].updated.includes(id);
    let lastOutputAt: number | null = null;
    let lastRate = 0;
    let lastCutAt = -Infinity;
    let stopScan = 0;
    let lastStopBeforePrev = -Infinity;
    const endIntervalSegments = (at: number) => {
      for (const seg of segments) {
        if (seg.intervalBased && seg.end > at) seg.end = at;
      }
    };
    for (let i = 1; i < list.length; i++) {
      const s = list[i];
      if (id !== undefined && s.updated && !s.updated.includes(id) && !s.cut) {
        continue;
      }
      if (!hasPrev) {
        prevAt = s.at;
        prevOut = output(s);
        hasPrev = true;
        if (s.cut) lastCutAt = s.at;
        continue;
      }
      while (stopScan < stopList.length && stopList[stopScan] <= prevAt) {
        lastStopBeforePrev = stopList[stopScan++];
      }
      const current = output(s);
      const dt = Math.max(0, s.at - prevAt);
      const delta = Math.max(0, current - prevOut);
      if (s.cut) {
        lastOutputAt = null;
        lastRate = 0;
        lastCutAt = s.at;
      } else if (delta > 0) {
        if (!s.coarse && delta > BATCH_FLUSH_TOKENS) {
          endIntervalSegments(s.at);
          // Turn-end batch flush: spread backward over `[start, s.at]` (up to 60s), clamped by any prior cut or stop,
          // and add a forward hold tail `[s.at, s.at + holdMs)` that `markStopped` still trims cleanly.
          // R13-8: keep effective spread at least `max(holdSec, delta / 250)` even when a barrier is close, and
          // include the forward hold in the denominator so total area never inflates above `delta`.
          const batchSec = Math.max(holdSec, delta / BATCH_FLUSH_BASE_RATE);
          const batchMs = Math.min(LiveFeed.window, batchSec * 1000);
          const barrier = Math.max(lastCutAt, lastStopBeforePrev);
          const rawStart = s.at - batchMs;
          const start = barrier > rawStart && barrier < s.at ? barrier : rawStart;
          const backSec = Math.max(0, (s.at - start) / 1000);
          const totalSpanSec = Math.max(batchSec, backSec + holdSec);
          const rate = delta / totalSpanSec;
          if (backSec > 0) batches.push({ start, end: s.at, rate });
          segments.push({ start: s.at, end: s.at + holdMs, rate, intervalBased: false });
          lastOutputAt = s.at;
          lastRate = rate;
        } else {
          let start = s.at;
          let end = s.at + holdMs;
          let rate: number;
          let continuous = false;
          let intervalBased = false;
          const inWindow = lastOutputAt !== null && s.at - lastOutputAt <= holdMs && lastStopBeforePrev < lastOutputAt;
          const rawSpanSec = inWindow
            ? Math.max(0.5, (s.at - lastOutputAt!) / 1000)
            : Math.max(minSpanMs / 1000, dt / 1000);
          const candidateRate = delta / rawSpanSec;
          if (s.coarse && dt > 0) {
            start = prevAt;
            end = i === list.length - 1 ? s.at + holdMs : s.at;
            rate = delta / Math.max(holdSec, dt / 1000);
            intervalBased = true;
            endIntervalSegments(start);
          } else {
            // R13-7: any prior interval-based segment always ends on the next output reading so its area stays exact.
            endIntervalSegments(start);
            if (
              inWindow
              && lastRate > 0
              && candidateRate >= lastRate * 0.5
              && candidateRate <= lastRate * 2
            ) {
              rate = candidateRate;
              continuous = true;
              intervalBased = true;
            } else {
              rate = delta / holdSec;
            }
          }
          // Only continuous-stream readings replace an immediately preceding hold-amortized burst; non-continuous jumps
          // overlay on unexpired hold-amortized segments so no burst is truncated early (`LIVE-RATE-3`).
          if (continuous && segments.length) {
            const prevSeg = segments[segments.length - 1];
            if (prevSeg.end > start) prevSeg.end = start;
          }
          segments.push({ start, end, rate, intervalBased });
          lastOutputAt = s.at;
          lastRate = s.coarse ? rate : candidateRate;
        }
      }
      prevAt = s.at;
      prevOut = current;
    }

    // Apply stop markers to forward held segments: any segment that started at or before `tStop` ends by `tStop`.
    if (stopList.length && segments.length) {
      let si = 0;
      for (const seg of segments) {
        while (si < stopList.length && stopList[si] < seg.start) si++;
        if (si < stopList.length && stopList[si] < seg.end) {
          seg.end = stopList[si];
        }
      }
    }

    // Sweep line across all forward holds + backward batch segments in O((segments + batches) log N + times).
    const events: { at: number; dr: number; dc: number }[] = [];
    for (const seg of segments) {
      if (seg.end > seg.start && seg.rate > 0) {
        events.push({ at: seg.start, dr: seg.rate, dc: 1 });
        events.push({ at: seg.end, dr: -seg.rate, dc: -1 });
      }
    }
    for (const b of batches) {
      if (b.end > b.start && b.rate > 0) {
        events.push({ at: b.start, dr: b.rate, dc: 1 });
        events.push({ at: b.end, dr: -b.rate, dc: -1 });
      }
    }
    events.sort((a, b) => a.at - b.at);

    const out = new Array<number | null>(times.length);
    let evIdx = 0;
    let activeRate = 0;
    let activeCount = 0;
    for (let ti = 0; ti < times.length; ti++) {
      const at = times[ti];
      while (evIdx < events.length && events[evIdx].at <= at) {
        activeRate += events[evIdx].dr;
        activeCount += events[evIdx].dc;
        evIdx++;
      }
      if (activeCount <= 0) {
        activeCount = 0;
        activeRate = 0;
      }
      if (at < firstSampleAt) {
        out[ti] = null;
        continue;
      }
      const totalRate = Math.max(0, activeRate);
      out[ti] = totalRate < RATE_FLOOR ? 0 : totalRate;
    }
    return out;
  }
}

/** Two readings the same: nothing added between them. */
function same(a: Sample, b: Sample): boolean {
  return Math.abs(a.total - b.total) < 0.5 && Math.abs(a.output - b.output) < 0.5 && Math.abs(a.cost - b.cost) < 1e-9;
}

/** The reading `f` of the way from `a` to `b`, at `at`. */
function between(a: Sample, b: Sample, f: number, at: number): Sample {
  const mix = (x: number, y: number) => x + (y - x) * f;
  const each = (from: Record<string, number>, to: Record<string, number>) =>
    Object.fromEntries([...new Set([...Object.keys(from), ...Object.keys(to)])].map((id) => [id, mix(from[id] ?? 0, to[id] ?? 0)]));
  return { at, total: mix(a.total, b.total), output: mix(a.output, b.output), cost: mix(a.cost, b.cost), parts: each(a.parts, b.parts), outputs: each(a.outputs ?? {}, b.outputs ?? {}) };
}

/** A rate as the header writes it: 1.2K, 340, 12, 3, 0 (whole integers below 1K so the tail never spins decimals). */
export function rateText(value: number): string {
  const rounded = Math.round(Math.max(0, value));
  if (rounded >= 1000) return compact(Math.round(rounded / 100) * 100);
  return String(rounded);
}

/** A round top for the scale, close above the highest value so the line fills the chart. */
export function nice(value: number): number {
  const power = Math.pow(10, Math.floor(Math.log10(Math.max(1, value))));
  return [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10].map((f) => f * power).find((v) => v >= value) ?? value;
}

export function compact(value: number): string {
  const [number, unit] = value >= 1e9 ? [value / 1e9, 'B'] : value >= 1e6 ? [value / 1e6, 'M'] : value >= 1e3 ? [value / 1e3, 'K'] : [value, ''];
  return (Math.round(number) === number ? String(number) : number.toFixed(1)) + unit;
}

export type Scale = { lo: number; height: number };

/** The scale for a window: from `base` (0, the window's left edge), a round height over what was added since, never
 *  below a small floor so an idle line lies flat along the bottom. */
export const scaleFor = (base: number, top: number): Scale => ({ lo: base, height: nice(Math.max(2000, (top - base) * 1.04)) });

/** Partway through the zoom between scales: the height shrinks by the same proportion each moment (a steady zoom), and
 *  the line's end moves smoothly from where it stood on the first scale to where it stands on the second. */
export function zoom(a: Scale, b: Scale, anchor: number, e: number): Scale {
  const height = a.height * Math.pow(b.height / a.height, e), from = (anchor - a.lo) / a.height, to = (anchor - b.lo) / b.height;
  return { lo: anchor - (from + (to - from) * e) * height, height };
}

export const easeInOut = (t: number) => { t = Math.min(1, Math.max(0, t)); return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2; };
