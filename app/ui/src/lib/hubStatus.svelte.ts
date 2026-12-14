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

/** Changing cards to rows changes the height of the observed container. Do that outside
 *  ResizeObserver delivery so rotating a phone cannot cause a layout feedback loop. */
export function fleetLayout(box: HTMLElement, setCompact: (compact: boolean) => void) {
  const measure = () => setCompact(box.clientWidth > 0 && box.clientWidth < 640);
  let frame = 0;
  const observer = new ResizeObserver(() => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(measure);
  });
  measure();
  observer.observe(box);
  return { destroy() { observer.disconnect(); cancelAnimationFrame(frame); } };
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
  onlineGen?: number; onlineSince?: number; offlineAt?: number; clockSkew?: number;
  today?: { day: string; start?: number; dayEnd?: number; tokens: number; outputTokens: number; requests: number; costUsd?: number };
}
export interface Point {
  t: number;
  at?: number;
  sampleAt?: number;
  coarse?: boolean;
  gen?: number;
  preSession?: boolean;
  device: string;
  rate: number;
  tools: Record<string, number>;
  output?: number;
  outputs?: Record<string, number>;
}
export interface Activity { seq: number; t: number; device: string; name: string; kind: 'online' | 'offline' | 'working' | 'idle'; tools: string[] }
export interface HubStatus {
  statsTag?: string;
  now: number; today?: string; usageVersion: number; hubBoot?: string; heartbeat: number; liveInterval: number; devices: Device[];
  hubCanDelete: boolean; hubAuthProtected: boolean; samples?: { epoch?: string; seq: number; points: Point[] }; events?: Activity[];
  /** The Hub's own Starmeter version (older Hubs leave it out). */
  hubVersion?: string;
}

/** Whether Starmeter version `a` is older than `b` (6.0.9 before 6.0.10), read as the engine reads releases: a
 *  pre-release comes before its release (6.0.52-rc.1 before 6.0.52, rc.2 after rc.1) and build metadata after a "+"
 *  is left out (6.0.52+1 is 6.0.52). */
export function olderVersion(a: string, b: string): boolean {
  const split = (v: string) => {
    const bare = v.trim().replace(/^v/i, '').split('+')[0];
    const dash = bare.indexOf('-');
    return {
      core: (dash < 0 ? bare : bare.slice(0, dash)).split('.').map((x) => Number.parseInt(x, 10) || 0),
      pre: dash < 0 ? [] : bare.slice(dash + 1).split('.'),
    };
  };
  const x = split(a), y = split(b);
  for (let i = 0; i < Math.max(x.core.length, y.core.length); i++) {
    if ((x.core[i] ?? 0) !== (y.core[i] ?? 0)) return (x.core[i] ?? 0) < (y.core[i] ?? 0);
  }
  if (!x.pre.length || !y.pre.length) return x.pre.length > 0 && y.pre.length === 0;
  for (let i = 0; i < Math.max(x.pre.length, y.pre.length); i++) {
    const p = x.pre[i], q = y.pre[i];
    if (p === undefined || q === undefined) return p === undefined;
    if (p === q) continue;
    const pn = /^\d+$/.test(p), qn = /^\d+$/.test(q);
    // Numbers by their value, before words; words by their letters.
    if (pn && qn) {
      if (Number(p) !== Number(q)) return Number(p) < Number(q);
      continue;
    }
    if (pn !== qn) return pn;
    return p < q;
  }
  return false;
}

/** The newest Starmeter among the devices, or ''. */
export function newestVersion(devices: { version?: string }[]): string {
  return devices.reduce<string>((best, d) => (d.version && (!best || olderVersion(best, d.version)) ? d.version : best), '');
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
  private sampleEpoch = '';
  private viewKey = '';
  private snapshotKey = '';
  private lastSnapshots = new Map<string, { value: Snapshot; key: string }>();
  private freshUntil = 0;
  private skew = 0;
  private hasSkew = false;
  private lastOutput = new Map<string, number>();
  private lastDeviceTools = new Map<string, Record<string, number>>();
  private lastSampleAt = new Map<string, number>();
  private lastSampleKey = new Map<string, string>();
  private deviceSampleCount = new Map<string, number>();
  private appliedSessionKey = new Map<string, string>();
  private prevOnline = new Map<string, boolean>();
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
    this.lastSampleKey.clear();
    this.deviceSampleCount.clear();
    this.appliedSessionKey.clear();
    this.prevOnline.clear();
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
    const latestOnline = new Map<string, number>();
    const latestOffline = new Map<string, number>();
    for (const ev of this.events) {
      if (ev.kind === 'online') {
        const cur = latestOnline.get(ev.device);
        if (cur === undefined || ev.t > cur) latestOnline.set(ev.device, ev.t);
      } else if (ev.kind === 'offline') {
        const cur = latestOffline.get(ev.device);
        if (cur === undefined || ev.t > cur) latestOffline.set(ev.device, ev.t);
      }
    }
    const pointServerSec = (pt: Point, dev: Device | undefined) => {
      if (pt.at !== undefined && Number.isFinite(pt.at)) return pt.at;
      const devSkew = dev?.clockSkew ?? 0;
      return pt.sampleAt !== undefined ? pt.sampleAt - devSkew : pt.t;
    };
    const sampleIdentity = (
      pt: Point,
      sessionKey: string | undefined,
      isPreSession: boolean,
      toolEntries: [string, number][],
    ): string => {
      if (pt.sampleAt === undefined) return '';
      const toolsSig = toolEntries.length
        ? [...toolEntries].sort(([a], [b]) => a.localeCompare(b)).map(([k, v]) => `${k}:${v}`).join(',')
        : '';
      return `${sessionKey ?? ''}|${isPreSession ? 'pre' : 'cur'}|${pt.sampleAt}|${pt.output ?? ''}|${toolsSig}`;
    };
    const deviceSession = (id: string, dev: Device | undefined) => {
      const onlineGen = dev?.onlineGen;
      const onlineSince = dev?.onlineSince && dev.onlineSince > 0 ? dev.onlineSince : latestOnline.get(id);
      const offlineAt = dev?.offlineAt ?? latestOffline.get(id);
      const key = onlineGen !== undefined && onlineGen > 0
        ? `gen:${onlineGen}`
        : onlineSince !== undefined
          ? `since:${onlineSince}`
          : undefined;
      const hasReconnected = (onlineGen !== undefined && onlineGen > 1)
        || (offlineAt !== undefined && (onlineSince === undefined || offlineAt <= onlineSince));
      return { key, onlineGen, onlineSince, offlineAt, hasReconnected };
    };
    const isPreSessionPoint = (pt: Point, dev: Device | undefined): boolean => {
      if (pt.preSession) return true;
      const session = deviceSession(pt.device, dev);
      if (session.onlineGen !== undefined && session.onlineGen > 0 && pt.gen !== undefined && pt.gen > 0) {
        if (pt.gen < session.onlineGen) return true;
      } else if (session.onlineSince !== undefined && pt.t + 1e-3 < session.onlineSince) {
        return true;
      }
      if (session.onlineSince !== undefined && pt.sampleAt !== undefined) {
        const devSkew = dev?.clockSkew ?? 0;
        if (pt.sampleAt - devSkew + 2.0 < session.onlineSince) return true;
      }
      return false;
    };
    const incoming = [...(value.samples?.points ?? [])]
      .filter((p) => p.t >= value.now - 130 && (route === 'live' || p.device === device))
      .sort((a, b) => pointServerSec(a, byId.get(a.device)) - pointServerSec(b, byId.get(b.device)) || a.t - b.t);
    const newLandings: { id: string; tokens: number; at: number }[] = [];
    const landedIds = new Set<string>();

    if (route === 'live') {
      const lastPreSec = new Map<string, number>();
      const applyFleetReconnect = (id: string, sessionKey: string, stopSec: number | undefined) => {
        if (stopSec !== undefined && Number.isFinite(stopSec)) {
          this.feed.markStopped(this.toBrowserMs(stopSec), id);
        }
        this.feed.resetSource(id);
        this.lastOutput.delete(id);
        this.lastDeviceTools.delete(id);
        this.lastSampleAt.delete(id);
        this.lastSampleKey.delete(id);
        this.deviceSampleCount.delete(id);
        this.appliedSessionKey.set(id, sessionKey);
      };
      // HUB-UX-R2: clear a device's live sampling baseline whenever it goes offline or reconnects so post-reconnect
      // rate-only heartbeats cannot inherit stale pre-offline readiness.
      for (const d of value.devices) {
        const wasOnline = this.prevOnline.get(d.id);
        if (!d.online || wasOnline === false) {
          this.feed.resetSource(d.id);
          this.deviceSampleCount.delete(d.id);
          this.lastOutput.delete(d.id);
          this.lastDeviceTools.delete(d.id);
          this.lastSampleAt.delete(d.id);
          this.lastSampleKey.delete(d.id);
        }
        this.prevOnline.set(d.id, d.online);
      }
      const hadPreSession = new Set<string>();
      for (const pt of incoming) {
        const dev = byId.get(pt.device);
        if (dev && (!dev.online || dev.live === 'unsupported' || dev.live === 'off')) continue;
        const toolEntries = pt.outputs ? Object.entries(pt.outputs) : [];
        if (pt.output == null && toolEntries.length === 0) continue;
        const session = deviceSession(pt.device, dev);
        const isPreSession = isPreSessionPoint(pt, dev);
        if (!isPreSession && session.key !== undefined && this.appliedSessionKey.get(pt.device) !== session.key) {
          const prevApplied = this.appliedSessionKey.get(pt.device);
          if (hadPreSession.has(pt.device) || session.hasReconnected || prevApplied !== undefined) {
            const preEnd = lastPreSec.get(pt.device);
            const stopSec = session.offlineAt !== undefined && preEnd !== undefined
              ? Math.max(session.offlineAt, preEnd)
              : (session.offlineAt ?? preEnd);
            applyFleetReconnect(pt.device, session.key, stopSec);
          } else {
            this.appliedSessionKey.set(pt.device, session.key);
          }
        }
        // Deduplicate retransmitted identical measurements in both coarse AND confirmed live modes (`R13-3`, Hub R8-3).
        const measKey = sampleIdentity(pt, session.key, isPreSession, toolEntries);
        if (measKey && this.lastSampleKey.get(pt.device) === measKey) {
          continue;
        }
        if (pt.coarse && pt.sampleAt !== undefined && this.lastSampleAt.get(pt.device) === pt.sampleAt) {
          continue;
        }
        if (measKey) this.lastSampleKey.set(pt.device, measKey);
        if (pt.sampleAt !== undefined) this.lastSampleAt.set(pt.device, pt.sampleAt);
        const serverSec = pointServerSec(pt, dev);
        const at = this.toBrowserMs(serverSec);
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
          if (!replay && !isPreSession) newLandings.push({ id: pt.device, tokens: effOutput - prev, at });
        }
        this.lastOutput.set(pt.device, effOutput);
        if (isPreSession) {
          hadPreSession.add(pt.device);
          const curPre = lastPreSec.get(pt.device);
          if (curPre === undefined || serverSec > curPre) lastPreSec.set(pt.device, serverSec);
        } else {
          this.deviceSampleCount.set(pt.device, (this.deviceSampleCount.get(pt.device) ?? 0) + 1);
        }
        this.feed.addParts(at, new Map<string, Part>([[pt.device, { tokens: effOutput, output: effOutput, cost: 0 }]]), {
          perSource: true,
          coarse: !!pt.coarse,
        });
      }
      // Replay/live boundary: check every known device (not only `events`, which cap at 30) so a reconnected device
      // with only pre-session/cached samples closes its old curve and stays `—` until this session yields samples.
      for (const d of value.devices) {
        const session = deviceSession(d.id, d);
        if (session.key === undefined || this.appliedSessionKey.get(d.id) === session.key) continue;
        const prevApplied = this.appliedSessionKey.get(d.id);
        if (hadPreSession.has(d.id) || session.hasReconnected || prevApplied !== undefined) {
          const preEnd = lastPreSec.get(d.id);
          const stopSec = session.offlineAt !== undefined && preEnd !== undefined
            ? Math.max(session.offlineAt, preEnd)
            : (session.offlineAt ?? preEnd);
          applyFleetReconnect(d.id, session.key, stopSec);
        } else {
          this.appliedSessionKey.set(d.id, session.key);
        }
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
      const session = deviceSession(device, dev);
      let lastPreSec: number | undefined;
      const applyDeviceReconnect = (sessionKey: string, stopSec: number | undefined) => {
        if (stopSec !== undefined && Number.isFinite(stopSec)) {
          const stopMs = this.toBrowserMs(stopSec);
          this.feed.markStopped(stopMs, TOTAL_ONLY_ID);
          for (const toolId of this.lastOutput.keys()) {
            this.feed.markStopped(stopMs, toolId);
          }
        }
        this.feed.resetSource(TOTAL_ONLY_ID);
        for (const toolId of this.lastOutput.keys()) {
          this.feed.resetSource(toolId);
        }
        this.lastOutput.clear();
        this.lastSampleAt.delete(device);
        this.lastSampleKey.delete(device);
        this.deviceSampleCount.delete(device);
        this.sawPerTool = false;
        this.appliedSessionKey.set(device, sessionKey);
      };
      const wasOnline = this.prevOnline.get(device);
      if (!dev || !dev.online) {
        this.deviceSampleCount.delete(device);
      } else if (wasOnline === false) {
        this.resetFeed();
        this.feed.intervalMs = Math.max(1_000, intervalSec * 1000);
        this.skew = targetSkew;
        this.hasSkew = true;
      }
      this.prevOnline.set(device, !!dev?.online);
      let hadPreSession = false;
      for (const pt of incoming) {
        if (!dev?.online) continue;
        const toolEntries = pt.outputs ? Object.entries(pt.outputs) : [];
        if (toolEntries.length === 0 && pt.output == null) continue;
        const isPreSession = isPreSessionPoint(pt, dev);
        if (!isPreSession && session.key !== undefined && this.appliedSessionKey.get(device) !== session.key) {
          const prevApplied = this.appliedSessionKey.get(device);
          if (hadPreSession || session.hasReconnected || prevApplied !== undefined) {
            const stopSec = session.offlineAt !== undefined && lastPreSec !== undefined
              ? Math.max(session.offlineAt, lastPreSec)
              : (session.offlineAt ?? lastPreSec);
            applyDeviceReconnect(session.key, stopSec);
          } else {
            this.appliedSessionKey.set(device, session.key);
          }
        }
        const measKey = sampleIdentity(pt, session.key, isPreSession, toolEntries);
        if (measKey && this.lastSampleKey.get(pt.device) === measKey) {
          continue;
        }
        if (pt.coarse && pt.sampleAt !== undefined && this.lastSampleAt.get(pt.device) === pt.sampleAt) {
          continue;
        }
        if (measKey) this.lastSampleKey.set(pt.device, measKey);
        if (pt.sampleAt !== undefined) this.lastSampleAt.set(pt.device, pt.sampleAt);
        const serverSec = pointServerSec(pt, dev);
        const at = this.toBrowserMs(serverSec);
        if (toolEntries.length > 0) {
          // Format switch from total-only -> per-tool: close & reset the synthetic total series cleanly without double-counting.
          if (!this.sawPerTool && this.lastOutput.has(TOTAL_ONLY_ID)) {
            this.feed.markStopped(at, TOTAL_ONLY_ID);
            this.feed.resetSource(TOTAL_ONLY_ID);
            this.lastOutput.delete(TOTAL_ONLY_ID);
            if (!isPreSession) this.deviceSampleCount.delete(device);
          }
          this.sawPerTool = true;
          const parts = new Map<string, Part>();
          for (const [toolId, val] of toolEntries) {
            parts.set(toolId, { tokens: val, output: val, cost: 0 });
            const prev = this.lastOutput.get(toolId);
            if (prev !== undefined && val > prev + 0.5) {
              landedIds.add(toolId);
              if (!replay && !isPreSession) newLandings.push({ id: toolId, tokens: val - prev, at });
            }
            this.lastOutput.set(toolId, val);
          }
          if (isPreSession) {
            hadPreSession = true;
            if (lastPreSec === undefined || serverSec > lastPreSec) lastPreSec = serverSec;
          } else {
            this.deviceSampleCount.set(device, (this.deviceSampleCount.get(device) ?? 0) + 1);
          }
          this.feed.addParts(at, parts, { perSource: true, coarse: !!pt.coarse });
        } else if (pt.output != null) {
          // Format switch from per-tool -> total-only (e.g. after reconnect or client downgrade): close prior tool series
          // cleanly and start a fresh total-only baseline so Device Detail matches Fleet Live without double-counting.
          if (this.sawPerTool) {
            for (const toolId of this.lastOutput.keys()) {
              if (toolId === TOTAL_ONLY_ID) continue;
              this.feed.markStopped(at, toolId);
              this.feed.resetSource(toolId);
            }
            this.lastOutput.clear();
            this.sawPerTool = false;
            if (!isPreSession) this.deviceSampleCount.delete(device);
          }
          const prev = this.lastOutput.get(TOTAL_ONLY_ID);
          if (prev !== undefined && pt.output > prev + 0.5) {
            landedIds.add(TOTAL_ONLY_ID);
            if (!replay && !isPreSession) newLandings.push({ id: TOTAL_ONLY_ID, tokens: pt.output - prev, at });
          }
          this.lastOutput.set(TOTAL_ONLY_ID, pt.output);
          if (isPreSession) {
            hadPreSession = true;
            if (lastPreSec === undefined || serverSec > lastPreSec) lastPreSec = serverSec;
          } else {
            this.deviceSampleCount.set(device, (this.deviceSampleCount.get(device) ?? 0) + 1);
          }
          this.feed.addParts(at, new Map<string, Part>([[TOTAL_ONLY_ID, { tokens: pt.output, output: pt.output, cost: 0 }]]), {
            perSource: true,
            coarse: !!pt.coarse,
          });
        }
      }
      if (session.key !== undefined && this.appliedSessionKey.get(device) !== session.key) {
        const prevApplied = this.appliedSessionKey.get(device);
        if (hadPreSession || session.hasReconnected || prevApplied !== undefined) {
          const stopSec = session.offlineAt !== undefined && lastPreSec !== undefined
            ? Math.max(session.offlineAt, lastPreSec)
            : (session.offlineAt ?? lastPreSec);
          applyDeviceReconnect(session.key, stopSec);
        } else {
          this.appliedSessionKey.set(device, session.key);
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

  /** Returns whether a specific device has an independently measured live rate on Fleet Live (`HUB-UX-R2`).
   *  Requires >= 2 cumulative samples (or 1 baseline sample while idle); rate-only heartbeats without cumulative output
   *  and sibling devices' samples never turn an unmeasured device from `—` into a fake `0`. */
  hasDeviceLiveRate(device: Device): boolean {
    if (!device.online || device.live !== 'on') return false;
    const count = this.deviceSampleCount.get(device.id) ?? 0;
    if (count >= 2) return true;
    return count === 1 && device.state !== 'working';
  }

  /** Builds the `LiveChartSource` passed into `StageLiveChart` for the Fleet Live page (`#view=live`). */
  fleetChartSource(status: HubStatus): LiveChartSource {
    const eligibleIds = new Set(
      status.devices.filter((d) => d.online && (d.live === 'on' || d.live === 'starting')).map((d) => d.id),
    );
    const runningIds = new Set(
      status.devices.filter((d) => d.online && d.state === 'working' && eligibleIds.has(d.id)).map((d) => d.id),
    );
    const names = new Map(status.devices.map((d) => [d.id, d.name]));
    const singleDevice = status.devices.length === 1 ? status.devices[0] : null;
    return {
      feed: this.feed,
      version: this.feedVersion,
      working: runningIds.size > 0,
      // HUB-UX-R2: Fleet Live headline, device rows, and Device Detail share the exact same per-device readiness check.
      ready: () => status.devices.some((d) => this.hasDeviceLiveRate(d)),
      names,
      runningIds,
      runningStarted: this.runningStarted,
      extraIds: singleDevice ? [] : eligibleIds,
      // HUB-UX-02: 1 registered device coincides with total -> draw one curve labeled with the device name;
      // 2+ devices show total first plus each online live-capable device.
      singleSeriesLabel: singleDevice ? singleDevice.name : undefined,
      legendFilter: singleDevice ? () => false : (id) => eligibleIds.has(id),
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
      ready: () => this.hasDeviceLiveRate(device),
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

  start(route: HubRoute, device: string, range: string, group: string, fresh: boolean, liveDevice = false, verifyShare = false) {
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    let failures = 0;
    let loading = false;
    let first = true;

    const watch = route === 'live' || (route === 'device' && liveDevice);
    const watchDevice = route === 'device' && liveDevice ? device : '';
    const statsDevice = route === 'device' && !liveDevice ? device : '';
    const wantStats = route === 'home' || (route === 'device' && !liveDevice);
    // R13-12: clear previous snapshot error on route/range/device switch so Live or another page isn't stuck in error.
    this.statsTrouble = false;

    const key = [route, liveDevice ? 'live' : 'stats', watchDevice].join('/');
    if (this.viewKey !== key || fresh) {
      this.cursor = 0;
      this.sampleEpoch = '';
      this.points = [];
      this.events = [];
      this.viewKey = key;
      this.resetFeed();
    }
    const statsRoute = [range, group, statsDevice].join('/');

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

    // Initial reads race each other. Tag the figures with the version they actually contain, so the next
    // status poll catches an intervening upload, an hour boundary or a restart with the same counter.
    const stamp = (status: HubStatus, snapshot?: Snapshot) => {
      const data = snapshot?.dashboard;
      return JSON.stringify([statsRoute, data?.hubBoot ?? status.hubBoot, data?.usageVersion ?? status.usageVersion,
        data?.hubCanDelete ?? status.hubCanDelete, data?.statsTag ?? status.statsTag
          ?? Math.floor(((data?.hubBoot && data.fetchedAt) || status.now) / 3600)]);
    };
    // Repeat visits can render the whole range immediately. Validate its original stamp
    // again on the status response, even when the user's last action was a very fast switch.
    const cached = wantStats ? this.lastSnapshots.get(statsRoute) : undefined;
    const reusable = !verifyShare && cached && this.status && cached.key === stamp(this.status);
    if (cached && reusable && !fresh) {
      this.snapshot = cached.value;
      this.snapshotKey = cached.key;
      this.rangeOptions = cached.value.rangeOptions ?? [];
      this.lastSnapshots.delete(statsRoute);
      this.lastSnapshots.set(statsRoute, cached);
    } else if (this.snapshot?.dashboard && (this.snapshot.dashboard.deviceScope ?? 'all') !== (statsDevice || 'all')) {
      // Never show the previous device's data under another device's name.
      this.snapshot = null;
      this.snapshotKey = '';
    }
    const accept = (value: Snapshot, status: HubStatus) => {
      this.snapshot = value;
      this.snapshotKey = stamp(status, value);
      this.lastSnapshots.delete(statsRoute);
      if (this.lastSnapshots.size >= 32) this.lastSnapshots.delete(this.lastSnapshots.keys().next().value!);
      this.lastSnapshots.set(statsRoute, { value, key: this.snapshotKey });
      this.rangeOptions = value.rangeOptions ?? [];
      this.statsTrouble = false;
    };
    const statistics = async (status: HubStatus) => {
      loading = true;
      try {
        const value = await readSnapshot(range, group, statsDevice, abort.signal);
        if (!abort.signal.aborted) accept(value, status);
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
        const parallelSnap = isFirst && wantStats && (!this.snapshot || !reusable)
          ? (loading = true, readSnapshot(range, group, statsDevice, abort.signal).then(
              (value) => ({ ok: true as const, value }),
              (error) => ({ ok: false as const, error }),
            ).finally(() => { loading = false; }))
          : null;
        const value = await readStatus(this.live(watch), justOpened, this.cursor, watchDevice, abort.signal, this.sampleEpoch);
        if (abort.signal.aborted) return;
        const initialSnap = parallelSnap ? await parallelSnap : null;
        if (abort.signal.aborted) return;
        const receivedAt = Date.now();
        first = false;
        failures = 0;
        this.trouble = false;
        this.auth = null;
        const initial = this.status?.now ?? value.now;
        if (initialSnap) {
          if (initialSnap.ok) {
            accept(initialSnap.value, value);
          } else if (denied(initialSnap.error)) {
            return;
          } else {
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
          const incomingEpoch = value.samples.epoch ?? '';
          const epochChanged = !!(incomingEpoch && this.sampleEpoch && incomingEpoch !== this.sampleEpoch);
          if (epochChanged) {
            // Hub restarted into a new process: we sent our previous `epoch`, so the Hub already replayed from seq=0.
            this.sampleEpoch = incomingEpoch;
            this.points = [...value.samples.points];
            this.events = [...(value.events ?? [])].slice(-30);
            this.cursor = value.samples.seq;
            this.resetFeed();
            reset = true;
          } else if (value.samples.seq < this.cursor || initial > value.now) {
            // Legacy/mock seq rollback without epoch header: reset cursor to 0 so the next poll replays all points.
            this.sampleEpoch = incomingEpoch;
            this.points = [...value.samples.points];
            this.events = [...(value.events ?? [])].slice(-30);
            this.cursor = value.samples.points.length > 0 ? value.samples.seq : 0;
            this.resetFeed();
            reset = true;
          } else {
            if (incomingEpoch) this.sampleEpoch = incomingEpoch;
            this.cursor = value.samples.seq;
            this.points = [...this.points.filter((p) => p.t >= value.now - 300), ...value.samples.points];
            this.events = [...this.events, ...(value.events ?? [])].slice(-30);
          }
          this.ingestLive(value, route, watchDevice, receivedAt, reset, wasInitialReplay || reset);
        }

        if (!initialSnap && wantStats && !loading && (!this.snapshot || stamp(value) !== this.snapshotKey || justOpened || this.statsTrouble)) {
          void statistics(value);
        }
      } catch (e) {
        if (abort.signal.aborted || denied(e)) return;
        this.trouble = true;
        if (verifyShare && first) this.statsTrouble = true;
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
