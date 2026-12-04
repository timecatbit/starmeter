import { HubAuthError, readSnapshot, readStatus } from './hubBackend';
import type { Entry, Snapshot } from './types';

const toolNames: Record<string, string> = {
  claude: 'Claude', codex: 'ChatGPT', opencodex: 'OpenCodex', magpie: 'Magpie', cursor: 'Cursor',
  'deepseek-harness': 'DeepSeek Harness', gemini: 'Gemini', opencode: 'OpenCode', qoder: 'Qoder', workbuddy: 'WorkBuddy',
};
export const toolName = (id: string) => toolNames[id] ?? id;

export interface Device {
  id: string; name: string; os: string; arch: string; version: string; online: boolean; lastSeen: number; lastUsage: number;
  state: string; runningSessions: number; activeTools: string[]; outputRate: number; next: number;
  live: 'on' | 'starting' | 'standby' | 'off' | 'unsupported'; liveReason?: string;
  today?: {day: string; start?: number; dayEnd?: number; tokens: number; outputTokens: number; requests: number; costUsd?: number};
}
export interface Point {t: number; device: string; rate: number; tools: Record<string,number>}
export interface Activity {seq: number; t: number; device: string; name: string; kind: 'online'|'offline'|'working'|'idle'; tools: string[]}
export interface HubStatus {
  now: number; today?: string; usageVersion: number; heartbeat: number; liveInterval: number; devices: Device[];
  hubCanDelete: boolean; hubAuthProtected: boolean; samples?: {seq: number; points: Point[]}; events?: Activity[];
}

export class HubReader {
  status = $state.raw<HubStatus | null>(null);
  snapshot = $state.raw<Snapshot | null>(null);
  rangeOptions = $state.raw<Entry[]>([]);
  points = $state.raw<Point[]>([]);
  events = $state.raw<Activity[]>([]);
  trouble = $state(false);
  statsTrouble = $state(false);
  fetching = $state(false);
  auth = $state<string | null>(null);
  private cursor = 0;
  private viewKey = '';
  private snapshotKey = '';

  // Each route / visibility lifetime owns its requests. A slow response from an old route cannot replace the new one.
  start(live: boolean, device: string, range: string, group: string, fresh: boolean) {
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    let failures = 0;
    let loading = false;
    let first = true;
    const key = [live, device].join('/');
    if (this.viewKey !== key || fresh) {
      this.cursor = 0; this.points = []; this.events = []; this.viewKey = key;
    }
    const statsRoute = [range, group, device].join('/');
    // Keep the labelled statistics and their picker in place while switching time ranges.
    // A different device has a different owner, so its previous figures must disappear immediately.
    if (this.snapshot?.dashboard && (this.snapshot.dashboard.deviceScope ?? 'all') !== (device || 'all')) this.snapshot = null;
    const denied = (e: unknown) => {
      if (!(e instanceof HubAuthError)) return false;
      this.auth = e.message; this.snapshot = null; this.status = null; this.snapshotKey = ''; this.events=[]; this.points=[]; return true;
    };
    const statistics = async (stamp: string) => {
      loading = true;
      try {
        const value = await readSnapshot(range, group, device, abort.signal);
        if (!abort.signal.aborted) { this.snapshot = value; this.rangeOptions = value.rangeOptions ?? []; this.snapshotKey = stamp; this.statsTrouble = false; }
      } catch (e) {
        if (!abort.signal.aborted && !denied(e)) this.statsTrouble = true;
      } finally { loading = false; }
    };
    const poll = async () => {
      let delay = live ? 2000 : 5000;
      try {
        const value = await readStatus(live, first && fresh, this.cursor, device, abort.signal);
        if (abort.signal.aborted) return;
        const justOpened = first && fresh;
        first = false; failures = 0; this.trouble = false; this.auth = null;
        const initial = this.status?.now ?? value.now;
        this.status = value;
        if (justOpened) this.freshUntil = value.now + 20;
        this.fetching = value.now < this.freshUntil && value.devices.some(d => d.online && value.now-d.lastUsage > 60);
        if (value.samples) {
          if (value.samples.seq < this.cursor || initial > value.now) { this.points=[]; this.events=[]; this.cursor=0; }
          else {
            this.cursor=value.samples.seq;
            this.points=[...this.points.filter(p => p.t >= value.now-300),...value.samples.points];
            this.events=[...this.events,...(value.events ?? [])].slice(-30);
          }
        }
        const stamp = [statsRoute,value.usageVersion,Math.floor(value.now/3600)].join('/');
        if (!live && !loading && (!this.snapshot || stamp !== this.snapshotKey || justOpened)) void statistics(stamp);
      } catch (e) {
        if (abort.signal.aborted || denied(e)) return;
        this.trouble=true;
        delay=[5000,10000,20000,30000][Math.min(failures++,3)];
      }
      if (!abort.signal.aborted && this.auth === null) timer=setTimeout(poll,delay);
    };
    void poll();
    return () => {abort.abort(); clearTimeout(timer);};
  }
  private freshUntil=0;
}
