// The unified web UI's backend when served by a self-hosted Starmeter Hub (`<meta name="starmeter-hub" content="1">`).
// Talks to `/api/v1/snapshot` and `/api/v1/live` with `X-Starmeter-Token` (matching HUB-3 / HUB-9 security rules:
// `#token=` in the URL hash is saved to localStorage and cleared immediately from history; never sent in query params).
import type { ActionReceipt, Dashboard, HistoryPage, HistoryQuery, LiveAnswer, Snapshot } from './types';

const STORAGE_KEY = 'starmeter.hub.token';

function consumeHashToken(): string {
  if (typeof location !== 'undefined' && location.hash) {
    const params = new URLSearchParams(location.hash.slice(1));
    const hashToken = params.get('token')?.trim();
    if (hashToken) {
      try { localStorage.setItem(STORAGE_KEY, hashToken); } catch { /* ignore */ }
      // Preserve other hash params such as `#l=en` when stripping `#token=` (`HUB-18`).
      params.delete('token');
      const rest = params.toString();
      try { window.history.replaceState(null, '', location.pathname + location.search + (rest ? '#' + rest : '')); } catch { /* ignore */ }
      return hashToken;
    }
  }
  return '';
}

function readInitialToken(): string {
  const fromHash = consumeHashToken();
  if (fromHash) return fromHash;
  try { return localStorage.getItem(STORAGE_KEY)?.trim() ?? ''; } catch { return ''; }
}

let token = readInitialToken();
let range: string | null = null;
let group: string | null = null;
let device: string | null = null;
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((changed) => changed());

// Also accept `#token=...` pasted into an already-open tab (`HUB-21`).
if (typeof window !== 'undefined') {
  window.addEventListener('hashchange', () => {
    const next = consumeHashToken();
    if (next && next !== token) {
      token = next;
      pending.clear();
      tell();
    }
  });
}

/** Thrown when no token is saved yet or the Hub rejects it with 401 so App.svelte shows the Hub login gate. */
export class HubAuthError extends Error {
  /** True only when the server actually rejected a submitted token (401/403), not on initial unauthenticated open (`HUB-21`). */
  rejected: boolean;
  constructor(message = '', rejected = false) {
    super(message);
    this.name = 'HubAuthError';
    this.rejected = rejected;
  }
}

export class HubProblem extends Error {}

export function hasHubToken(): boolean {
  return token.length > 0;
}

export function setHubToken(next: string) {
  token = next.trim();
  try {
    if (token) localStorage.setItem(STORAGE_KEY, token);
    else localStorage.removeItem(STORAGE_KEY);
  } catch { /* ignore */ }
  pending.clear();
  tell();
}

export function clearHubToken() {
  setHubToken('');
}

/** Formats Hub hourly chart buckets & updated timestamp into the viewer's own browser timezone (`HUB-12`). */
function localizeHubDashboard(d: Dashboard | null | undefined): Dashboard | null | undefined {
  if (!d) return d;
  const pad = (n: number) => String(n).padStart(2, '0');
  const fmtHM = (sec: number) => {
    const dt = new Date(sec * 1000);
    return `${pad(dt.getHours())}:${pad(dt.getMinutes())}`;
  };
  let next: Dashboard = d;
  if (Array.isArray(d.bucketTimestamps) && d.bucketTimestamps.length === d.dates.length && d.bucketTimestamps.length > 0) {
    const dates = d.bucketTimestamps.map(fmtHM);
    const chartSpan = dates.length > 1 ? `${dates[0]}–${dates[dates.length - 1]}` : dates[0];
    next = { ...next, dates, chartSpan };
  }
  if (typeof d.fetchedAt === 'number' && Number.isFinite(d.fetchedAt) && d.fetchedAt > 0) {
    next = { ...next, updated: fmtHM(d.fetchedAt) };
  }
  return next;
}

async function request<T>(method: string, path: string): Promise<T> {
  const headers: Record<string, string> = {};
  if (token) headers['X-Starmeter-Token'] = encodeURIComponent(token);
  let answer: Response;
  try {
    answer = await fetch(path, {
      method,
      headers,
      cache: 'no-store',
      signal: AbortSignal.timeout(12_000),
    });
  } catch {
    throw new HubProblem('连不上自建 Hub，稍后会自动重试');
  }
  if (answer.status === 401 || answer.status === 403) {
    throw new HubAuthError(token ? '访问密码无效或已过期，请重新输入' : '', Boolean(token));
  }
  if (!answer.ok) {
    throw new HubProblem(`Hub 暂时没有返回数据（HTTP ${answer.status}），稍后会自动重试`);
  }
  return answer.json() as Promise<T>;
}

const get = <T>(path: string) => request<T>('GET', path);

export async function deleteHubDevice(id: string): Promise<void> {
  await request<unknown>('DELETE', `/api/v1/devices/${encodeURIComponent(id)}`);
  if (device === id) device = null;
  pending.clear();
  tell();
}

const pending = new Map<string, Promise<unknown>>();
function once<T>(path: string): Promise<T> {
  const known = pending.get(path) as Promise<T> | undefined;
  if (known) return known;
  const asked = get<T>(path).finally(() => pending.delete(path));
  pending.set(path, asked);
  return asked;
}

const query = (pairs: [string, string | null][]) => {
  const given = pairs.filter((pair): pair is [string, string] => pair[1] !== null && pair[1] !== '').map(([k, v]) => `${k}=${encodeURIComponent(v)}`);
  return given.length ? '?' + given.join('&') : '';
};

export const snapshot = async (): Promise<Snapshot> => {
  const snap = await once<Snapshot>('/api/v1/snapshot' + query([['range', range], ['group', group], ['device', device]]));
  return snap.dashboard ? { ...snap, dashboard: localizeHubDashboard(snap.dashboard) } : snap;
};
export const dashboard = async (asked: string): Promise<Dashboard> => {
  const snap = await once<Snapshot>('/api/v1/snapshot' + query([['range', asked], ['group', group], ['device', device]]));
  if (!snap.dashboard) throw new HubProblem('Hub 暂无统计数据');
  return localizeHubDashboard(snap.dashboard)!;
};
export const live = async (_history = false): Promise<LiveAnswer> => {
  const answer = await once<LiveAnswer>('/api/v1/live' + query([['device', device]]));
  return { ...answer, dashboard: localizeHubDashboard(answer.dashboard) ?? null, received: Date.now() };
};
export const recent = async () => ({ at: Date.now() / 1000, history: [] });
export const history = async (_params: HistoryQuery = {}): Promise<HistoryPage> => ({
  items: [], total: 0, hotCount: 0, archivedCount: 0, hasMore: false, sources: [],
});

export async function action(asked: string[]): Promise<ActionReceipt> {
  if (asked[0] === 'set-range' && asked[1]) {
    range = asked[1];
    tell();
    return { status: 'done' };
  }
  if (asked[0] === 'set-group' && asked[1]) {
    group = asked[1];
    tell();
    return { status: 'done' };
  }
  if (asked[0] === 'set-device-scope' && asked[1]) {
    device = asked[1] === 'all' ? null : asked[1];
    tell();
    return { status: 'done' };
  }
  if (asked[0] === 'refresh-view' || asked[0] === 'refresh-live') {
    tell();
    return { status: 'done' };
  }
  return { status: 'cancelled' };
}

export const onChange = (changed: () => void) => {
  listeners.add(changed);
  return () => listeners.delete(changed);
};

setInterval(() => { if (document.visibilityState === 'visible') tell(); }, 15_000);
document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible') tell(); });
