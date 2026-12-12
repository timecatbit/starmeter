// The unified web UI's backend when served by a self-hosted Starmeter Hub (`<meta name="starmeter-hub" content="1">`).
// Talks to `/api/v1/snapshot` and `/api/v1/status` with `X-Starmeter-Token` (matching HUB-3 / HUB-9 security rules:
// `#token=` in the URL hash is saved to localStorage and cleared immediately from history; never sent in query params).
import type { Dashboard, Entry, Snapshot } from './types';
import type { Language } from './i18n.svelte';

const STORAGE_KEY = 'starmeter.hub.token';
/** The upload key an admin gave, which can write and remove devices: kept until this tab closes, so whoever uses the
 *  browser later can't (UX-10); on this device as well only when asked to remember it (用户：加上，默认不勾), until
 *  admin mode is left. */
const ADMIN_KEY = 'starmeter.hub.admin';

function consumeHashToken(): string {
  if (typeof location === 'undefined' || !location.hash) return '';
  const params = new URLSearchParams(location.hash.slice(1));
  const hashToken = params.get('token')?.trim() ?? '';
  // An admin's upload key handed over by the desktop app (its 打开网页看板), for this tab only.
  const adminGiven = params.get('admin')?.trim() ?? '';
  if (!hashToken && !adminGiven) return '';
  if (hashToken) {
    try { localStorage.setItem(STORAGE_KEY, hashToken); } catch { /* ignore */ }
  }
  if (adminGiven) {
    // Not setHubAdminKey: this runs as the module loads, before the snapshots it clears exist.
    try { sessionStorage.setItem(ADMIN_KEY, adminGiven); } catch { /* ignore */ }
  }
  // Preserve other hash params such as `#l=en` when stripping the keys (`HUB-18`).
  params.delete('token');
  params.delete('admin');
  const rest = params.toString();
  try { window.history.replaceState(history.state, '', location.pathname + location.search + (rest ? '#' + rest : '')); } catch { /* ignore */ }
  return hashToken;
}

function rememberedAdminKey(): string {
  try { return localStorage.getItem(ADMIN_KEY)?.trim() ?? ''; } catch { return ''; }
}

function adminKey(): string {
  try { return sessionStorage.getItem(ADMIN_KEY)?.trim() || rememberedAdminKey(); } catch { return rememberedAdminKey(); }
}

/** Whether the key this tab manages with is the one this device remembers (not an older one left there while a newer
 *  one came in the address, R16-06). */
export function hubAdminRemembered(): boolean {
  const remembered = rememberedAdminKey();
  return !!remembered && remembered === adminKey();
}

/** Another tab left admin mode (it forgot the key on this device): this tab forgets the same key too, so no tab goes
 *  on managing with a key the user took back (R16-06). A tab that only read the remembered key (opened after it was
 *  remembered) has none of its own and goes with it as well; a key of this tab's own, a different one, stays (R17-05).
 *  The site's storage cleared from another tab comes without a key. True when this tab's key changed. */
export function followHubAdminElsewhere(event: StorageEvent): boolean {
  const cleared = event.key === null;
  if (!cleared && (event.key !== ADMIN_KEY || event.newValue)) return false;
  const forgotten = cleared ? '' : (event.oldValue?.trim() ?? '');
  try {
    const own = sessionStorage.getItem(ADMIN_KEY)?.trim() ?? '';
    if (own && own !== forgotten) return false;
    if (own) sessionStorage.removeItem(ADMIN_KEY);
  } catch { /* a tab that can't read its own storage manages with the remembered key alone */ }
  snapshots.clear();
  return true;
}

/** An admin's upload key for this tab, remembered on this device too when asked, or none: forgotten in both (UX-10). */
export function setHubAdminKey(next: string, remember = false) {
  const key = next.trim();
  try {
    if (key) sessionStorage.setItem(ADMIN_KEY, key);
    else sessionStorage.removeItem(ADMIN_KEY);
  } catch { /* ignore */ }
  try {
    if (key && remember) localStorage.setItem(ADMIN_KEY, key);
    else localStorage.removeItem(ADMIN_KEY);
  } catch { /* ignore */ }
  snapshots.clear();
}

function readInitialToken(): string {
  const fromHash = consumeHashToken();
  if (fromHash) return fromHash;
  try { return localStorage.getItem(STORAGE_KEY)?.trim() ?? ''; } catch { return ''; }
}

let token = readInitialToken();
const snapshots = new Map<string, {etag: string; value: Snapshot}>();
/** A key put in the address of a page already open: taken, and whether one was (the page reads again with it). */
export function acceptHashToken(): boolean {
  const before = adminKey();
  const next = consumeHashToken();
  if (next) setHubToken(next);
  return !!next || adminKey() !== before;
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
  snapshots.clear();
}

/** 退出登录 and a password typed again at the login: an admin's key goes too, else it would keep signing this browser
 *  in over the password (R16-01). */
export function clearHubToken() {
  setHubToken('');
  setHubAdminKey('');
}

/** Whether an upload key would let this browser manage the Hub's devices, asked with that key alone: nothing is kept
 *  until the Hub says yes, so a mistyped key never stands in for the password, not even for a moment (R16-02). */
export async function checkHubAdminKey(key: string): Promise<'ok' | 'wrong' | 'unreachable'> {
  const candidate = key.trim();
  if (!candidate) return 'wrong';
  try {
    const answer = await request('GET', '/api/v1/status?watch=0&fresh=0', new AbortController().signal,
      (response) => response.json() as Promise<{ hubCanDelete?: boolean }>, undefined, candidate);
    return answer.hubCanDelete ? 'ok' : 'wrong';
  } catch (error) {
    return error instanceof HubAuthError ? 'wrong' : 'unreachable';
  }
}

/** Formats Hub `asOf` timestamp by page language (`HUB-DISP-1`): omits readings <= 1h old; older readings use
 *  24h Chinese (`12月5日 14:57`) or 12h English (`Dec 5, 2:57 PM`). `StagePlans` wraps this with `截至 {time}`. */
export function formatHubAsOf(asOf: number, nowSec: number, lang: Language): string | undefined {
  if (!asOf || asOf <= 0) return undefined;
  if (nowSec - asOf <= 3600) return undefined;
  const dt = new Date(asOf * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  if (lang === 'en') {
    const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
    const h24 = dt.getHours();
    const h12 = h24 % 12 || 12;
    const ampm = h24 >= 12 ? 'PM' : 'AM';
    return `${MONTHS[dt.getMonth()]} ${dt.getDate()}, ${h12}:${pad(dt.getMinutes())} ${ampm}`;
  }
  return `${dt.getMonth() + 1}月${dt.getDate()}日 ${pad(dt.getHours())}:${pad(dt.getMinutes())}`;
}

/** Rewrites multi-key API balance suffixes `¥223.30 (2)` -> `¥223.30 · 2 个 Key` on Hub only (`HUB-DISP-6`). */
export function clarifyHubKeyCount(value: string | undefined): string | undefined {
  if (!value) return value;
  return value.replace(/\s+\((\d+)\)$/, ' · $1 个 Key');
}

/** Applies Hub-only entry display rules before localization (`HUB-DISP-6`). */
export function prepareHubSnapshot(raw: Snapshot): Snapshot {
  return {
    ...raw,
    entries: raw.entries.map((row) => ({
      ...row,
      value: clarifyHubKeyCount(row.value),
    })),
  };
}

/** Attaches language-aware `asOfLabel` strings after localization (`HUB-DISP-1`) without overwriting `detail`. */
export function applyHubEntryTimes(entries: Entry[], nowSec: number, lang: Language): Entry[] {
  return entries.map((row) => {
    if (!row.asOf || !row.value) return row;
    const formatted = formatHubAsOf(row.asOf, nowSec, lang);
    return { ...row, asOfLabel: formatted };
  });
}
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
    if (d.rangeKey === 'yesterday' && d.dates.at(-1) === '24:00' && dates.at(-1) === '23:59') dates[dates.length - 1] = '24:00';
    const chartSpan = dates.length > 1 ? `${dates[0]}–${dates[dates.length - 1]}` : dates[0];
    next = { ...next, dates, chartSpan };
  }
  if (typeof d.fetchedAt === 'number' && Number.isFinite(d.fetchedAt) && d.fetchedAt > 0) {
    next = { ...next, updated: fmtHM(d.fetchedAt) };
  }
  return next;
}

async function request<T>(
  method: string, path: string, signal: AbortSignal, read: (response: Response) => Promise<T>, etag?: string, only?: string,
): Promise<T> {
  const headers: Record<string, string> = {};
  const admin = only === undefined ? adminKey() : '';
  const key = only ?? (admin || token);
  if (key) headers['X-Starmeter-Token'] = encodeURIComponent(key);
  if (etag) headers['If-None-Match'] = etag;

  // Keep navigation cancellation and a budget for reading the whole response on Safari 16 as well.
  const controller = new AbortController();
  const abort = () => controller.abort();
  if (signal.aborted) abort();
  signal.addEventListener('abort', abort, { once: true });
  const timer = setTimeout(abort, 12_000);
  try {
    const response = await fetch(path, { method, headers, cache: 'no-store', signal: controller.signal });
    if (signal.aborted) throw new DOMException('Aborted', 'AbortError');
    if ([401, 403].includes(response.status)) {
      if (only !== undefined) throw new HubAuthError('', true);
      // An admin's key the Hub no longer takes (it was changed): forgotten here and on this device, and the request asked
      // again with the password, so the board never stays locked behind it (R16-01).
      if (admin) {
        if (admin === adminKey()) setHubAdminKey('');
        if (method === 'GET' && token) return await request(method, path, signal, read, etag);
        throw new HubAuthError('上报 Key 已失效，已退出管理模式', true);
      }
      throw new HubAuthError(token ? '访问密码无效或已过期，请重新输入' : '', !!token);
    }
    if (!response.ok && response.status !== 304) throw new HubProblem(String(response.status));
    return await read(response);
  } finally {
    clearTimeout(timer);
    signal.removeEventListener('abort', abort);
  }
}

export async function readStatus(watch: boolean, fresh: boolean, since: number, device: string, signal: AbortSignal, epoch = ''): Promise<import('./hubStatus.svelte').HubStatus> {
  const q = new URLSearchParams({watch: watch ? '1':'0', fresh: fresh ? '1':'0'});
  if (watch && since) q.set('since',String(since));
  if (watch && since && epoch) q.set('epoch', epoch);
  if (watch && device) q.set('device',device);
  const sent = adminKey();
  const status = await request('GET', '/api/v1/status?' + q, signal, response => response.json() as Promise<import('./hubStatus.svelte').HubStatus>);
  // A public Hub answers an old admin key as it answers anyone: it says so (hubCanDelete false), and the key goes.
  if (sent && sent === adminKey() && status.hubCanDelete === false) setHubAdminKey('');
  return status;
}

export async function readSnapshot(range: string, group: string, device: string, signal: AbortSignal): Promise<Snapshot> {
  const q = new URLSearchParams({range, group});
  if (device) q.set('device',device);
  const path = '/api/v1/snapshot?'+q;
  const saved = snapshots.get(path);
  return request('GET', path, signal, async result => {
    if (result.status === 304 && saved) {
      if (snapshots.get(path) === saved) {
        snapshots.delete(path);
        snapshots.set(path, saved);
      }
      return saved.value;
    }
    const raw: Snapshot = await result.json();
    if (signal.aborted) throw new DOMException('Aborted', 'AbortError');
    const value = { ...raw, dashboard: localizeHubDashboard(raw.dashboard) };
    snapshots.delete(path);
    if (snapshots.size >= 32) snapshots.delete(snapshots.keys().next().value!);
    snapshots.set(path,{etag: result.headers.get('etag') ?? '', value});
    return value;
  }, saved?.etag);
}

export async function deleteHubDevice(id: string): Promise<void> {
  await request('DELETE','/api/v1/devices/'+encodeURIComponent(id), new AbortController().signal, async () => {});
  snapshots.clear();
}
