// The unified web UI's backend when served by a self-hosted Starmeter Hub (`<meta name="starmeter-hub" content="1">`).
// Talks to `/api/v1/snapshot` and `/api/v1/live` with `X-Starmeter-Token` (matching HUB-3 / HUB-9 security rules:
// `#token=` in the URL hash is saved to localStorage and cleared immediately from history; never sent in query params).
import type { ActionReceipt, Dashboard, HistoryPage, HistoryQuery, LiveAnswer, Snapshot } from './types';

const STORAGE_KEY = 'starmeter.hub.token';

function readInitialToken(): string {
  if (typeof location !== 'undefined' && location.hash) {
    const hashToken = new URLSearchParams(location.hash.slice(1)).get('token')?.trim();
    if (hashToken) {
      try { localStorage.setItem(STORAGE_KEY, hashToken); } catch { /* ignore */ }
      try { window.history.replaceState(null, '', location.pathname + location.search); } catch { /* ignore */ }
      return hashToken;
    }
  }
  try { return localStorage.getItem(STORAGE_KEY)?.trim() ?? ''; } catch { return ''; }
}

let token = readInitialToken();
let range: string | null = null;
let group: string | null = null;
let device: string | null = null;
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((changed) => changed());

/** Thrown when no token is saved yet or the Hub rejects it with 401 so App.svelte shows the Hub login gate. */
export class HubAuthError extends Error {
  constructor(message = '请输入 Hub 密钥以登录') {
    super(message);
    this.name = 'HubAuthError';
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

async function get<T>(path: string): Promise<T> {
  if (!token) throw new HubAuthError();
  let answer: Response;
  try {
    answer = await fetch(path, {
      headers: { 'X-Starmeter-Token': encodeURIComponent(token) },
      cache: 'no-store',
      signal: AbortSignal.timeout(12_000),
    });
  } catch {
    throw new HubProblem('连不上自建 Hub，稍后会自动重试');
  }
  if (answer.status === 401 || answer.status === 403) {
    throw new HubAuthError('密钥无效或已过期，请重新输入');
  }
  if (!answer.ok) {
    throw new HubProblem(`Hub 暂时没有返回数据（HTTP ${answer.status}），稍后会自动重试`);
  }
  return answer.json() as Promise<T>;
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

export const snapshot = () => once<Snapshot>('/api/v1/snapshot' + query([['range', range], ['group', group], ['device', device]]));
export const dashboard = async (asked: string): Promise<Dashboard> => {
  const snap = await once<Snapshot>('/api/v1/snapshot' + query([['range', asked], ['group', group], ['device', device]]));
  if (!snap.dashboard) throw new HubProblem('Hub 暂无统计数据');
  return snap.dashboard;
};
export const live = async (_history = false): Promise<LiveAnswer> => {
  const answer = await once<LiveAnswer>('/api/v1/live' + query([['device', device]]));
  return { ...answer, received: Date.now() };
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

setInterval(() => { if (token && document.visibilityState === 'visible') tell(); }, 15_000);
document.addEventListener('visibilitychange', () => { if (token && document.visibilityState === 'visible') tell(); });
