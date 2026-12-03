// The panel's data on a phone (在手机上看): the computer's app serves this page and, behind the key in the address's
// fragment (#k=…, never sent by the browser on its own), the homepage's figures. Read-only: a range picked here is the
// phone's own (the computer keeps its own), as is the cards' grouping, and nothing else is done from the phone. The figures are asked for again
// every 15 seconds while the page is in view.
import type { ActionReceipt, Dashboard, HistoryPage, HistoryQuery, LiveAnswer, Snapshot } from './types';

const key = new URLSearchParams(location.hash.slice(1)).get('k') ?? '';
let range: string | null = null;
/** The cards' grouping on this phone (工具 / 模型 / 项目), its own as the range is. */
let group: string | null = null;
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((changed) => changed());

/** Why the phone has no fresh figures: the key is no longer the server's, or the computer can't be reached. */
export class PhoneProblem extends Error {}

async function get<T>(path: string): Promise<T> {
  let answer: Response;
  try {
    answer = await fetch(path, { headers: { 'X-Starmeter-Key': key }, cache: 'no-store', signal: AbortSignal.timeout(12_000) });
  } catch {
    throw new PhoneProblem('连不上电脑：电脑可能睡着了、换了网络，或者已经停止手机查看');
  }
  if (answer.status === 403) throw new PhoneProblem('链接已失效：在电脑上重新打开“网络访问 → 单设备”，再扫一次码');
  // Cloudflare's own answers when the public link has no computer behind it (530: the tunnel is down; 502–504 and
  // 52x: nothing answered through it). The computer's own server never sends these.
  if (answer.status === 530 || (answer.status >= 502 && answer.status <= 504) || (answer.status >= 520 && answer.status <= 527)) {
    throw new PhoneProblem('外网链接连不上电脑：电脑可能睡着了、断了网，或者外网链接已关闭');
  }
  if (!answer.ok) throw new PhoneProblem(`电脑暂时没有返回数据（HTTP ${answer.status}），稍后会自动重试`);
  return answer.json() as Promise<T>;
}

/** The reading on its way, if any: another ask for the same one waits for it instead of sending a second. */
const pending = new Map<string, Promise<unknown>>();
function once<T>(path: string): Promise<T> {
  const known = pending.get(path) as Promise<T> | undefined;
  if (known) return known;
  const asked = get<T>(path).finally(() => pending.delete(path));
  pending.set(path, asked);
  return asked;
}

const query = (pairs: [string, string | null][]) => {
  const given = pairs.filter((pair): pair is [string, string] => pair[1] !== null).map(([k, v]) => `${k}=${encodeURIComponent(v)}`);
  return given.length ? '?' + given.join('&') : '';
};
export const snapshot = () => once<Snapshot>('/api/snapshot' + query([['range', range], ['group', group]]));
export const dashboard = (asked: string) => once<Dashboard>('/api/dashboard' + query([['range', asked], ['group', group]]));
/** A live answer with when it came, on this page's clock (its figures are of that moment, whenever they are taken). */
const asked = (path: string) => once<LiveAnswer>(path).then((answer) => ({ ...answer, received: Date.now() }));
/** The live view's first reading, asked for as the page starts, along with its figures: asked only once the page was
 *  drawn, the sessions at work came a round trip after everything else (用户：为什么工具会话胶囊是在页面刷新之后1-2后
 *  才出现呢？就很突兀). Null once taken; errors surface directly to live(true) so a dead server fails once instead of
 *  waiting through two 12s timeouts. */
let ahead: Promise<LiveAnswer & { received: number }> | null = key ? asked('/api/live?history=1') : null;
ahead?.catch(() => {});
/** How old the reading asked ahead may be when the live view takes it: older (the figures were long in coming), it
 *  asks again. */
const AHEAD_FOR = 2500;
/** 网页版's live view, asked every couple of seconds while it is on screen (today's figures, 会话, the turns' starts). */
export async function live(history = false): Promise<LiveAnswer> {
  if (history && ahead) {
    const first = ahead;
    ahead = null;
    const answer = await first;
    if (Date.now() - answer.received < AHEAD_FOR) return answer;
  }
  return asked('/api/live' + (history ? '?history=1' : ''));
}
/** The computer's last minutes (with a live answer: the phone server keeps no other way to ask). */
export const recent = async () => { const answer = await live(true); return { at: answer.at, history: answer.history ?? [] }; };
export const history = (params: HistoryQuery = {}) => once<HistoryPage>('/api/history' + query([
  ['limit', params.limit !== undefined ? String(params.limit) : null],
  ['offset', params.offset !== undefined ? String(params.offset) : null],
  ['beforeTs', params.beforeTs !== undefined ? String(params.beforeTs) : null],
  ['beforeId', params.beforeId ?? null],
  ['source', params.source ?? null],
  ['q', params.q ?? null],
  ['scope', params.scope ?? null],
  ['since', params.since !== undefined ? String(params.since) : null],
  ['until', params.until !== undefined ? String(params.until) : null],
]));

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
  // The panel's own refreshes are answered by reading again; everything else stays on the computer.
  if (asked[0] === 'refresh-view' || asked[0] === 'refresh-live') return { status: 'done' };
  return { status: 'cancelled' };
}

export const onChange = (changed: () => void) => { listeners.add(changed); return () => listeners.delete(changed); };

setInterval(() => { if (document.visibilityState === 'visible') tell(); }, 15_000);
document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible') tell(); });
