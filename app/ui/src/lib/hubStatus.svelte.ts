import { HubAuthError, readSnapshot, readStatus } from './hubBackend';
import { compact, LiveFeed, type Part } from './live';
import { deviceColour, type LiveChartSource } from './liveCurve';
import type { Entry, Snapshot } from './types';

export type HubRoute = 'home' | 'live' | 'device';

/** Synthetic series ID for legacy devices that report aggregate `output` without per-tool `outputs` (`HUB-CURVE-1`). */
export const TOTAL_ONLY_ID = '__total__';

const toolNames: Record<string, string> = {
  claude: 'Claude', codex: 'ChatGPT', opencodex: 'OpenCodex', magpie: 'Magpie', cursor: 'Grok Build',
  'deepseek-harness': 'DeepSeek Harness', gemini: 'Gemini', opencode: 'OpenCode', qoder: 'Qoder', workbuddy: 'WorkBuddy',
};
export const toolName = (id: string) => toolNames[id] ?? id;

export function osLabel(os: string): string {
  if (os === 'macos') return 'macOS';
  if (os === 'linux') return 'Linux';
  if (os === 'windows') return 'Windows';
  return os;
}

/** Human-friendly chip/architecture label (`DESIGN.md` §3.2 / `UX-18`). */
export function chipLabel(os: string, arch: string, tr: (s: string) => string): string {
  const a = arch.toLowerCase();
  if (!a) return '';
  if (os === 'macos') {
    if (a === 'aarch64' || a === 'arm64') return tr('Apple 芯片');
    if (a === 'x86_64' || a === 'amd64') return 'Intel';
  } else {
    if (a === 'aarch64' || a === 'arm64') return 'ARM64';
    if (a === 'x86_64' || a === 'amd64') return 'x64';
  }
  return arch;
}

export function platformLabel(d: Pick<Device, 'os' | 'arch'>, tr: (s: string) => string): string {
  return [osLabel(d.os), chipLabel(d.os, d.arch, tr)].filter(Boolean).join(' · ');
}

/** Concrete date+time string for offline `lastSeen` (e.g. `12月3日 14:20` / `Dec 3, 14:20`, `DESIGN.md` §3.5). */
export function formatOfflineTime(ts: number, locale?: string): string {
  if (!ts || ts <= 0) return '';
  return new Date(ts * 1000).toLocaleString(locale, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
}

/** Offline time for device table rows (`HUB-ROW-1`): `HH:MM` when on the same local day, else date + `HH:MM`. */
export function formatRowOfflineTime(ts: number, now: number, locale?: string): string {
  if (!ts || ts <= 0) return '';
  const dt = new Date(ts * 1000);
  const ref = new Date(now * 1000);
  const sameDay = dt.getFullYear() === ref.getFullYear()
    && dt.getMonth() === ref.getMonth()
    && dt.getDate() === ref.getDate();
  if (sameDay) {
    return dt.toLocaleTimeString(locale, {
      hour: '2-digit',
      minute: '2-digit',
      hour12: false,
    });
  }
  return formatOfflineTime(ts, locale);
}

/** Device-reported output speed formatted for table rows (`HUB-ROW-1`, e.g. `12.8`, `42`, `1.2K`). */
export function formatOutputRate(rate: number): string {
  const clamped = Math.max(0, rate);
  if (clamped >= 1000) return compact(Math.round(clamped / 100) * 100);
  const rounded = Math.round(clamped * 10) / 10;
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1);
}

/** Working follow-up text beside the `工作中` pill (`HUB-ROW-1`): omits `正在用` and omits `0 个会话`. */
export function workingDetail(
  d: Pick<Device, 'activeTools' | 'runningSessions'>,
  tr: (s: string, vars?: Record<string, string | number>) => string,
): string {
  const tools = d.activeTools.map(toolName).join(' · ');
  const sessions = Math.max(0, d.runningSessions);
  if (tools && sessions > 0) return tr('{tools} · {n} 个会话', { tools, n: sessions });
  if (tools) return tools;
  if (sessions > 0) return tr('{n} 个会话', { n: sessions });
  return '';
}

/** Canonical href for opening a device page in the same tab or a new tab (`HUB-ROW-1`). */
export function deviceHref(id: string, fromLive = false): string {
  const encoded = encodeURIComponent(id);
  return fromLive ? `#device=${encoded}&from=live` : `#device=${encoded}`;
}

export function relativeTime(
  ts: number,
  now: number,
  tr: (s: string, vars?: Record<string, string | number>) => string,
  locale?: string,
): string {
  if (!ts || ts <= 0) return '';
  const age = Math.max(0, now - ts);
  if (age < 60) return tr('刚刚');
  if (age < 3600) return tr('{n} 分钟前', { n: Math.floor(age / 60) });
  if (age < 86400) return tr('{n} 小时前', { n: Math.floor(age / 3600) });
  if (age < 7 * 86400) return tr('{n} 天前', { n: Math.floor(age / 86400) });
  return new Date(ts * 1000).toLocaleString(locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
}

/** Working status copy omitting `0 个会话` and honoring singular/plural (`UX-29`). */
export function workingSentence(
  d: Pick<Device, 'activeTools' | 'runningSessions'>,
  tr: (s: string, vars?: Record<string, string | number>) => string,
): string {
  const tools = d.activeTools.map(toolName).join(' · ');
  const sessions = Math.max(0, d.runningSessions);
  if (tools && sessions > 0) return tr('正在用 {tools} · {n} 个会话', { tools, n: sessions });
  if (tools) return tr('正在用 {tools}', { tools });
  if (sessions > 0) return tr('正在工作 · {n} 个会话', { n: sessions });
  return tr('正在工作');
}

export function liveUnavailableReason(
  d: Pick<Device, 'live' | 'liveReason'>,
  liveInterval: number,
  tr: (s: string) => string,
): string {
  if (d.liveReason === 'swiftbar') return tr('SwiftBar 版不支持实时');
  if (d.live === 'unsupported') return tr('版本较旧，不支持实时');
  if (liveInterval === 0 || d.liveReason === 'hub_disabled') return tr('Hub 已关闭实时');
  return tr('这台设备关闭了实时');
}

export interface Device {
  id: string; name: string; os: string; arch: string; version: string; online: boolean; lastSeen: number; lastUsage: number;
  state: string; runningSessions: number; activeTools: string[]; outputRate: number; next: number;
  live: 'on' | 'starting' | 'standby' | 'off' | 'unsupported'; liveReason?: string;
  today?: { day: string; start?: number; dayEnd?: number; tokens: number; outputTokens: number; requests: number; costUsd?: number };
}
export interface Point {
  t: number;
  sampleAt?: number;
  coarse?: boolean;
  device: string;
  rate: number;
  tools: Record<string, number>;
  output?: number;
  outputs?: Record<string, number>;
}
export interface Activity { seq: number; t: number; device: string; name: string; kind: 'online' | 'offline' | 'working' | 'idle'; tools: string[] }
export interface HubStatus {
  now: number; today?: string; usageVersion: number; heartbeat: number; liveInterval: number; devices: Device[];
  hubCanDelete: boolean; hubAuthProtected: boolean; samples?: { seq: number; points: Point[] }; events?: Activity[];
}

export class HubReader {
  status = $state.raw<HubStatus | null>(null);
  snapshot = $state.raw<Snapshot | null>(null);
  rangeOptions = $state.raw<Entry[]>([]);
  points = $state.raw<Point[]>([]);
  events = $state.raw<Activity[]>([]);
  trouble = $state(false);
  /** The page shows 实时 (the devices asked to report every 2 s); and that it is paused, after ten minutes without a
   *  click, a touch or a key (UX-30). */
  watching = $state(false);
  livePaused = $state(false);
  statsTrouble = $state(false);
  fetching = $state(false);
  auth = $state<string | null>(null);

  /** Shared 1-minute `LiveFeed` driving both fleet live and device live curves (`HUB-CURVE-1`). */
  feed = new LiveFeed();
  feedVersion = $state(0);
  landings = $state.raw<{ id: string; tokens: number; at: number }[]>([]);
  readonly runningStarted = new Map<string, number>();

  private cursor = 0;
  private viewKey = '';
  private snapshotKey = '';
  private lastSnapshots = new Map<string, Snapshot>();
  private freshUntil = 0;
  private skew = 0;
  private hasSkew = false;
  private lastOutput = new Map<string, number>();
  private lastDeviceTools = new Map<string, Record<string, number>>();
  private lastSampleAt = new Map<string, number>();
  private prevWorking = new Map<string, boolean>();
  private prevTools = new Set<string>();
  private sawPerTool = false;

  clearCache() {
    this.lastSnapshots.clear();
    this.snapshotKey = '';
  }

  private resetFeed() {
    this.feed = new LiveFeed();
    this.feed.history = 2 * LiveFeed.window;
    this.landings = [];
    this.runningStarted.clear();
    this.lastOutput.clear();
    this.lastDeviceTools.clear();
    this.lastSampleAt.clear();
    this.prevWorking.clear();
    this.prevTools.clear();
    this.sawPerTool = false;
    this.hasSkew = false;
    this.feedVersion++;
  }

  /** Converts a Hub timestamp (seconds) onto the browser clock used by `LiveFeed` / `StageLiveChart`. */
  private toBrowserMs(serverSec: number): number {
    return serverSec * 1000 - this.skew;
  }

  private ingestLive(
    value: HubStatus,
    route: HubRoute,
    device: string,
    receivedAt: number,
    reset: boolean,
    replay: boolean,
  ) {
    if (route === 'home') return;
    const intervalSec = value.liveInterval > 0 ? value.liveInterval : 2;
    this.feed.intervalMs = Math.max(1_000, intervalSec * 1000);
    const targetSkew = value.now * 1000 - receivedAt;
    if (!this.hasSkew || reset || Math.abs(targetSkew - this.skew) > 2_000) {
      this.skew = targetSkew;
      this.hasSkew = true;
    }

    const byId = new Map(value.devices.map((d) => [d.id, d]));
    const incoming = [...(value.samples?.points ?? [])]
      .filter((p) => p.t >= value.now - 130 && (route === 'live' || p.device === device))
      .sort((a, b) => (a.sampleAt ?? a.t) - (b.sampleAt ?? b.t) || a.t - b.t);
    const newLandings: { id: string; tokens: number; at: number }[] = [];
    const landedIds = new Set<string>();

    if (route === 'live') {
      for (const pt of incoming) {
        const dev = byId.get(pt.device);
        if (dev && (dev.live === 'unsupported' || dev.live === 'off')) continue;
        const toolEntries = pt.outputs ? Object.entries(pt.outputs) : [];
        if (pt.output == null && toolEntries.length === 0) continue;
        // R13-3: skip duplicate normal-mode heartbeats that repeat the same 30-60s measurement timestamp.
        if (pt.coarse && pt.sampleAt !== undefined && this.lastSampleAt.get(pt.device) === pt.sampleAt) {
          continue;
        }
        if (pt.sampleAt !== undefined) this.lastSampleAt.set(pt.device, pt.sampleAt);
        const at = this.toBrowserMs(pt.sampleAt ?? pt.t);
        const prev = this.lastOutput.get(pt.device);
        let effOutput = pt.output ?? 0;
        if (toolEntries.length > 0) {
          const prevTools = this.lastDeviceTools.get(pt.device);
          const curTools: Record<string, number> = Object.fromEntries(toolEntries);
          if (prevTools && prev !== undefined) {
            // R13-2: only compare tools present in both readings so a newly enabled tool doesn't add its whole day total.
            let sharedCount = 0;
            let sharedDecreased = 0;
            let delta = 0;
            for (const [toolId, val] of toolEntries) {
              if (Object.hasOwn(prevTools, toolId)) {
                sharedCount++;
                if (val < prevTools[toolId] - 0.5) sharedDecreased++;
                else if (val > prevTools[toolId]) delta += val - prevTools[toolId];
              }
            }
            effOutput = sharedCount > 0 && sharedDecreased === sharedCount ? (pt.output ?? 0) : prev + delta;
          } else {
            effOutput = pt.output ?? toolEntries.reduce((s, [, v]) => s + v, 0);
          }
          this.lastDeviceTools.set(pt.device, curTools);
        }
        if (prev !== undefined && effOutput > prev + 0.5) {
          landedIds.add(pt.device);
          if (!replay) newLandings.push({ id: pt.device, tokens: effOutput - prev, at });
        }
        this.lastOutput.set(pt.device, effOutput);
        this.feed.addParts(at, new Map<string, Part>([[pt.device, { tokens: effOutput, output: effOutput, cost: 0 }]]), {
          perSource: true,
          coarse: !!pt.coarse,
        });
      }
      // Track working transitions so stopped/offline devices drop cleanly to 0 (`LIVE-RATE-1` / `HUB-CURVE-1`).
      for (const d of value.devices) {
        const active = d.online && d.state === 'working' && (d.live === 'on' || d.live === 'starting');
        if (active) {
          if (!this.runningStarted.has(d.id)) this.runningStarted.set(d.id, receivedAt);
        } else {
          this.runningStarted.delete(d.id);
          if (this.prevWorking.get(d.id)) {
            this.feed.markStopped(landedIds.has(d.id) ? receivedAt + 800 : receivedAt, d.id);
          }
        }
        this.prevWorking.set(d.id, active);
      }
    } else if (route === 'device' && device) {
      const dev = byId.get(device);
      for (const pt of incoming) {
        if (pt.coarse && pt.sampleAt !== undefined && this.lastSampleAt.get(pt.device) === pt.sampleAt) {
          continue;
        }
        if (pt.sampleAt !== undefined) this.lastSampleAt.set(pt.device, pt.sampleAt);
        const at = this.toBrowserMs(pt.sampleAt ?? pt.t);
        const toolEntries = pt.outputs ? Object.entries(pt.outputs) : [];
        if (toolEntries.length > 0) {
          // If this device switched from legacy total-only to per-tool outputs, reset so we don't double-count.
          if (!this.sawPerTool && this.lastOutput.has(TOTAL_ONLY_ID)) {
            this.resetFeed();
            this.feed.intervalMs = Math.max(1_000, intervalSec * 1000);
            this.skew = targetSkew;
            this.hasSkew = true;
          }
          this.sawPerTool = true;
          const parts = new Map<string, Part>();
          for (const [toolId, val] of toolEntries) {
            parts.set(toolId, { tokens: val, output: val, cost: 0 });
            const prev = this.lastOutput.get(toolId);
            if (prev !== undefined && val > prev + 0.5) {
              landedIds.add(toolId);
              if (!replay) newLandings.push({ id: toolId, tokens: val - prev, at });
            }
            this.lastOutput.set(toolId, val);
          }
          this.feed.addParts(at, parts, { perSource: true, coarse: !!pt.coarse });
        } else if (pt.output != null && !this.sawPerTool) {
          const prev = this.lastOutput.get(TOTAL_ONLY_ID);
          if (prev !== undefined && pt.output > prev + 0.5) {
            landedIds.add(TOTAL_ONLY_ID);
            if (!replay) newLandings.push({ id: TOTAL_ONLY_ID, tokens: pt.output - prev, at });
          }
          this.lastOutput.set(TOTAL_ONLY_ID, pt.output);
          this.feed.addParts(at, new Map<string, Part>([[TOTAL_ONLY_ID, { tokens: pt.output, output: pt.output, cost: 0 }]]), {
            perSource: true,
            coarse: !!pt.coarse,
          });
        }
      }
      const isWorking = !!(dev && dev.online && dev.state === 'working');
      const activeTools = new Set(isWorking ? dev!.activeTools : []);
      for (const toolId of activeTools) {
        if (!this.runningStarted.has(toolId)) this.runningStarted.set(toolId, receivedAt);
      }
      for (const prevTool of this.prevTools) {
        if (!activeTools.has(prevTool)) {
          this.runningStarted.delete(prevTool);
          this.feed.markStopped(landedIds.has(prevTool) ? receivedAt + 800 : receivedAt, prevTool);
        }
      }
      if (this.prevWorking.get(device) && !isWorking) {
        this.feed.markStopped(landedIds.has(TOTAL_ONLY_ID) ? receivedAt + 800 : receivedAt, TOTAL_ONLY_ID);
        for (const toolId of this.lastOutput.keys()) {
          this.feed.markStopped(landedIds.has(toolId) ? receivedAt + 800 : receivedAt, toolId);
        }
      }
      this.prevWorking.set(device, isWorking);
      this.prevTools = activeTools;
    }

    if (newLandings.length) this.landings = newLandings;
    this.feedVersion++;
  }

  /** Builds the `LiveChartSource` passed into `StageLiveChart` for the Fleet Live page (`#view=live`). */
  fleetChartSource(status: HubStatus): LiveChartSource {
    const eligibleIds = new Set(
      status.devices.filter((d) => d.online && (d.live === 'on' || d.live === 'starting')).map((d) => d.id),
    );
    const connected = status.devices.some((d) => d.online && d.live === 'on');
    const runningIds = new Set(
      status.devices.filter((d) => d.online && d.state === 'working' && eligibleIds.has(d.id)).map((d) => d.id),
    );
    const names = new Map(status.devices.map((d) => [d.id, d.name]));
    return {
      feed: this.feed,
      version: this.feedVersion,
      working: runningIds.size > 0,
      ready: () => this.feed.samples.length >= 2 || (connected && this.feed.samples.length >= 1),
      names,
      runningIds,
      runningStarted: this.runningStarted,
      extraIds: eligibleIds,
      // UX-28: only online live-capable devices appear in the fleet live curve legend.
      legendFilter: (id) => eligibleIds.has(id),
      colour: deviceColour,
      landings: this.landings,
    };
  }

  /** Builds the `LiveChartSource` passed into `StageLiveChart` for a Device page (`#device=<id>`). */
  deviceChartSource(device: Device): LiveChartSource {
    const runningIds = new Set(device.online && device.state === 'working' ? device.activeTools : []);
    const names = new Map<string, string>();
    for (const toolId of device.activeTools) names.set(toolId, toolName(toolId));
    for (const s of this.feed.samples) {
      for (const toolId of Object.keys(s.outputs ?? {})) {
        if (toolId !== TOTAL_ONLY_ID && !names.has(toolId)) names.set(toolId, toolName(toolId));
      }
    }
    return {
      feed: this.feed,
      version: this.feedVersion,
      working: device.online && device.state === 'working',
      ready: () => this.feed.samples.length >= 2 || (device.online && device.live === 'on' && this.feed.samples.length >= 1),
      names,
      runningIds,
      runningStarted: this.runningStarted,
      extraIds: runningIds,
      // Hide synthetic total-only key so legacy devices without `today.outputs` draw only the total curve (`HUB-CURVE-1`).
      legendFilter: (id) => id !== TOTAL_ONLY_ID,
      landings: this.landings.filter((l) => l.id !== TOTAL_ONLY_ID),
    };
  }

  // Each route / visibility lifetime owns its requests. A slow response from an old route cannot replace the new one.
  /** Whether this read asks the devices for 实时: while the page shows it and it isn't paused (UX-30). */
  private live(watch: boolean) {
    this.watching = watch;
    return watch && !this.livePaused;
  }

  start(route: HubRoute, device: string, range: string, group: string, fresh: boolean) {
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    let failures = 0;
    let loading = false;
    let first = true;

    const watch = route === 'live' || route === 'device';
    const watchDevice = route === 'device' ? device : '';
    const statsDevice = route === 'device' ? device : '';
    const wantStats = route === 'home' || route === 'device';
    // R13-12: clear previous snapshot error on route/range/device switch so Live or another page isn't stuck in error.
    this.statsTrouble = false;

    const key = [route, watchDevice].join('/');
    if (this.viewKey !== key || fresh) {
      this.cursor = 0;
      this.points = [];
      this.events = [];
      this.viewKey = key;
      this.resetFeed();
    }
    const statsRoute = [range, group, statsDevice].join('/');
    // Keep the labelled statistics and their picker in place while switching time ranges.
    // A different device has a different owner, so restore its cached snapshot (if any) or clear immediately.
    if (this.snapshot?.dashboard && (this.snapshot.dashboard.deviceScope ?? 'all') !== (statsDevice || 'all')) {
      this.snapshot = wantStats ? (this.lastSnapshots.get(statsRoute) ?? null) : null;
    } else if (!this.snapshot && wantStats) {
      this.snapshot = this.lastSnapshots.get(statsRoute) ?? null;
    }

    const denied = (e: unknown) => {
      if (!(e instanceof HubAuthError)) return false;
      this.auth = e.message;
      this.snapshot = null;
      this.status = null;
      this.snapshotKey = '';
      this.lastSnapshots.clear();
      this.events = [];
      this.points = [];
      this.resetFeed();
      return true;
    };

    const statistics = async (stamp: string) => {
      loading = true;
      try {
        const value = await readSnapshot(range, group, statsDevice, abort.signal);
        if (!abort.signal.aborted) {
          this.snapshot = value;
          this.lastSnapshots.set(statsRoute, value);
          this.rangeOptions = value.rangeOptions ?? [];
          this.snapshotKey = stamp;
          this.statsTrouble = false;
        }
      } catch (e) {
        if (!abort.signal.aborted && !denied(e)) this.statsTrouble = true;
      } finally {
        loading = false;
      }
    };

    const poll = async () => {
      let delay = watch ? 2000 : 5000;
      try {
        const isFirst = first;
        const justOpened = isFirst && fresh;
        // On initial open of a stats route without a cached snapshot, fetch status and snapshot in parallel so the
        // page paints complete figures in a single tick instead of flashing an empty device table with `—`.
        const parallelSnap = isFirst && wantStats && !this.snapshot
          ? (loading = true, readSnapshot(range, group, statsDevice, abort.signal).then(
              (value) => ({ ok: true as const, value }),
              (error) => ({ ok: false as const, error }),
            ).finally(() => { loading = false; }))
          : null;
        const value = await readStatus(this.live(watch), justOpened, this.cursor, watchDevice, abort.signal);
        if (abort.signal.aborted) return;
        const initialSnap = parallelSnap ? await parallelSnap : null;
        if (abort.signal.aborted) return;
        const receivedAt = Date.now();
        first = false;
        failures = 0;
        this.trouble = false;
        this.auth = null;
        const initial = this.status?.now ?? value.now;
        const stamp = [statsRoute, value.usageVersion, Math.floor(value.now / 3600)].join('/');
        if (initialSnap) {
          if (initialSnap.ok) {
            this.snapshot = initialSnap.value;
            this.lastSnapshots.set(statsRoute, initialSnap.value);
            this.rangeOptions = initialSnap.value.rangeOptions ?? [];
            this.snapshotKey = stamp;
            this.statsTrouble = false;
          } else if (!denied(initialSnap.error)) {
            this.statsTrouble = true;
          }
        }
        this.status = value;
        // Poll faster while waiting for a freshly connected device or its initial usage upload to land.
        if (!watch && (value.devices.length === 0 || value.devices.some((d) => d.online && d.lastUsage <= 0))) {
          delay = 2000;
        }
        if (justOpened) this.freshUntil = value.now + 20;
        // UX-25: devices that have never uploaded usage (`lastUsage === 0`) shouldn't pin the "fetching" notice for 20s.
        this.fetching = value.now < this.freshUntil
          && value.devices.some((d) => d.online && d.lastUsage > 0 && value.now - d.lastUsage > 60);

        let reset = false;
        if (value.samples) {
          const wasInitialReplay = this.cursor === 0;
          if (value.samples.seq < this.cursor || initial > value.now) {
            this.points = [];
            this.events = [];
            this.cursor = 0;
            this.resetFeed();
            reset = true;
          } else {
            this.cursor = value.samples.seq;
            this.points = [...this.points.filter((p) => p.t >= value.now - 300), ...value.samples.points];
            this.events = [...this.events, ...(value.events ?? [])].slice(-30);
          }
          this.ingestLive(value, route, watchDevice, receivedAt, reset, wasInitialReplay || reset);
        }

        if (!initialSnap && wantStats && !loading && (!this.snapshot || stamp !== this.snapshotKey || justOpened)) {
          void statistics(stamp);
        }
      } catch (e) {
        if (abort.signal.aborted || denied(e)) return;
        this.trouble = true;
        // Nothing is on its way while the Hub is out of reach: the foot kept saying 正在获取最新数据… (UX-25).
        this.fetching = false;
        delay = [5000, 10000, 20000, 30000][Math.min(failures++, 3)];
      }
      if (!abort.signal.aborted && this.auth === null) timer = setTimeout(poll, delay);
    };
    void poll();
    return () => {
      abort.abort();
      clearTimeout(timer);
    };
  }
}
