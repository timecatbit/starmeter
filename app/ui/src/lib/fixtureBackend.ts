// The fixture backend for a plain browser (dev server, Playwright). It serves app/ui/fixtures/*.json and keeps the
// choices made in the panel, as the Tauri app's fixture backend (app/src-tauri/src/fixtures.rs) does; the two follow
// the same rules. Pick a scenario with ?fixture=failed, ?fixture=pending or ?fixture=empty (a first run that found nothing).
import type { ActionReceipt, Dashboard, Entry, HistoryItem, HistoryPage, HistoryQuery, LiveAnswer, LiveReading, PresentationPreferences, ProviderUsage, Question, Snapshot } from './types';
import { addPhrases } from './i18n.svelte';

// The made-up session titles in English, for the English screenshots; a real title is the user's own and stays as it is.
addPhrases({ 重做设置页的分段控件: 'Redo the settings page segments', 修订论文的评估章节: 'Revise the evaluation section',
  迁移博客的图片目录: "Move the blog's image folder", 整理本周的周报: "Write up this week's report", '修好 CI 的缓存': 'Fix the CI cache' });

interface Fixture {
  snapshot: Snapshot;
  entryModules: (string | null)[];
  dashboards: Record<string, Dashboard>;
  cards: Record<string, { model: ProviderUsage[]; project: ProviderUsage[] }>;
}

const files = import.meta.glob<Fixture>('../../fixtures/*.json', { import: 'default' });
const logos = import.meta.glob<string>('../../../../assets/**/*.svg', { query: '?raw', import: 'default', eager: true });

const scenario = new URLSearchParams(location.search).get('fixture') ?? 'default';
const toBase64 = (text: string) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));
const logoData: Record<string, string> = {};
for (const [path, svg] of Object.entries(logos)) logoData[path.replace(/^.*\/assets\//, '')] = toBase64(svg);

/** The fixtures name logos as logo:<file>; the engine sends the file itself, base64. */
function expand<T>(value: T): T {
  if (Array.isArray(value)) return value.map(expand) as T;
  if (value && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [key, field] of Object.entries(value)) {
      out[key] = key === 'image' && typeof field === 'string' && field.startsWith('logo:') ? logoData[field.slice(5)] ?? '' : expand(field);
    }
    return out as T;
  }
  return value;
}

let data: Fixture | null = null;
async function load(): Promise<Fixture> {
  if (data) return data;
  const file = files[`../../fixtures/${scenario}.json`] ?? files['../../fixtures/default.json'];
  data = expand(await file());
  state.prefs = structuredClone(data.snapshot.preferences!);
  return data;
}

const state = {
  range: 'today',
  grouping: 'tool',
  prefs: null as PresentationPreferences | null,
  pinInterval: 2,
  menuBar: 'none',
  cny: false,
  live: 0,
  /** A just-picked range is still missing Magpie for a moment (the engine reads its sources one by one). */
  settling: false,
  /** ?pending-fails: once a range's figures have come in, Magpie's reading ended without any (暂不可用). */
  pendingFailed: false,
};
const listeners = new Set<() => void>();
export const onChange = (changed: () => void) => { listeners.add(changed); return () => listeners.delete(changed); };
const changed = () => setTimeout(() => listeners.forEach((f) => f()), 0);

const same = (a: string[] | undefined, b: string[]) => !!a && a.length === b.length && a.every((x, i) => x === b[i]);

/** A switch or a choice, saved: the same rule the panel shows it by. */
function applyChoice(list: Entry[], action: string[]): boolean {
  const index = list.findIndex((e) => same(e.action, action));
  if (index >= 0) {
    const entry = list[index];
    if (entry.radio) list.forEach((e, i) => { if (e.radio && e.action?.[0] === action[0]) e.checked = i === index; });
    else if (entry.checked !== undefined && (action.at(-1) === 'true' || action.at(-1) === 'false')) {
      entry.checked = action.at(-1) === 'true';
      entry.action = [...action.slice(0, -1), action.at(-1) === 'true' ? 'false' : 'true'];
    }
    return true;
  }
  return list.some((e) => applyChoice(e.children, action));
}

/** A parent row's value follows its chosen child (金额显示 · 人民币, 钉住时刷新 · 每 5 秒). */
function syncValues(list: Entry[]) {
  for (const e of list) {
    const chosen = e.children.find((c) => c.radio && c.checked);
    if (chosen && e.value !== undefined) e.value = chosen.label.replace(/（.*）$/, '');
    syncValues(e.children);
  }
}

/** Every range that reaches now creeps up on each live tick (what each tick adds adds up), so the pinned chart has
 *  something to draw whatever the range; yesterday stays as it was. */
function bump(d: Dashboard) {
  if (!state.live || d.rangeKey === 'yesterday') return;
  // ?live-grow=claude:400000,magpie:1000 sets what each tool adds a tick (tools far apart in size, for the log scale).
  const asked = new URLSearchParams(location.search).get('live-grow');
  const grow: Record<string, number> = asked
    ? Object.fromEntries(asked.split(',').map((pair) => pair.split(':')).map(([id, n]) => [id, Number(n)]))
    : { claude: 41_000, codex: 23_000, magpie: 9_000 };
  let ticks = 0;
  for (let k = 1; k <= state.live; k++) ticks += 0.6 + ((k * 7919) % 13) / 13;
  for (const p of d.providers) {
    const step = grow[p.id];
    if (!step) continue;
    const added = step * ticks;
    p.tokens += added;
    // Most of what a request adds is context read from the cache; a sliver is what the model wrote.
    p.output += added * 0.004;
    if (p.cost !== null) p.cost += added * 0.38e-6;
    p.requests += Math.round(state.live / 3);
    p.history[p.history.length - 1] += added;
    if (p.counted) { p.counted.tokens += added; p.counted.output = (p.counted.output ?? 0) + added * 0.004; p.counted.history[p.counted.history.length - 1] += added; }
  }
}

export async function dashboard(range: string): Promise<Dashboard> {
  const f = await load(), prefs = state.prefs!;
  const d = structuredClone(f.dashboards[range] ?? f.dashboards.today);
  bump(d);
  if (state.settling || state.pendingFailed) {
    // Magpie not read yet (or its reading failed): its card waits, and the clients it carried count all their own
    // requests for now.
    for (const p of d.providers) {
      if (p.id === 'magpie') { p.available = false; p.status = state.settling ? '待同步' : '暂不可用'; }
      else delete p.counted;
    }
  }
  d.providers = d.providers.filter((p) => prefs.visible.includes(p.id));
  d.showSummary = prefs.visible.includes('summary');
  if (!prefs.visible.includes('heatmap')) d.heatmap = null;
  d.allowCollapse = prefs.allowCollapse;
  d.expandedProviders = prefs.expandedProviders;
  d.grouping = state.grouping;
  if (state.grouping !== 'tool' && d.providers.length) {
    d.cards = structuredClone(f.cards[range]?.[state.grouping as 'model' | 'project'] ?? []);
    d.groupNote = null;
  }
  if (state.cny) d.currency = { code: 'CNY', symbol: '¥', rate: 7.1, note: '欧洲央行 2026-11-18 参考汇率 7.1000' };
  return d;
}

/** As the engine does: each group (between separators) in the order the rows were dragged into; a row that is no
 *  module stays last. */
function ordered(entries: Entry[], order: string[]): Entry[] {
  const out: Entry[] = [];
  let group: Entry[] = [];
  const rank = (e: Entry) => (e.module && order.includes(e.module) ? order.indexOf(e.module) : e.module ? order.length : order.length + 1);
  const close = () => { out.push(...group.map((e, i) => ({ e, i })).sort((a, b) => rank(a.e) - rank(b.e) || a.i - b.i).map((x) => x.e)); group = []; };
  for (const e of entries) {
    if (e.separator) { close(); out.push(e); } else group.push(e);
  }
  close();
  return out;
}

export async function snapshot(): Promise<Snapshot> {
  const f = await load(), prefs = state.prefs!;
  const s = structuredClone(f.snapshot);
  const entries: Entry[] = [];
  f.snapshot.entries.forEach((e, i) => {
    const key = f.entryModules[i];
    if (key && !prefs.visible.includes(key)) return;
    if (e.separator && (!entries.length || entries.at(-1)!.separator)) return;
    entries.push(s.entries[i]);
  });
  while (entries.at(-1)?.separator) entries.pop();
  s.entries = ordered(entries, prefs.homeOrder ?? []);
  s.dashboard = await dashboard(state.range);
  s.rangeOptions = s.rangeOptions?.map((o) => ({ ...o, checked: o.action?.[1] === state.range }));
  s.preferences = structuredClone(prefs);
  s.appearance = prefs.appearance;
  s.theme = prefs.theme;
  s.pinInterval = state.pinInterval;
  const today = state.menuBar === 'cost' ? (await dashboard('today')).providers.reduce((sum, p) => sum + ((p.counted ?? p).cost ?? 0), 0) : 0;
  s.menuBarText = state.menuBar === 'cost' ? (state.cny ? '¥' + (today * 7.1).toFixed(2) : '$' + today.toFixed(2)) : state.menuBar === 'quota' ? '91%' : '';
  // 通用 → 主页顺序, as the engine writes it: custom once a row was dragged, with the way back.
  const order = findEntry(s.moduleOptions ?? [], (e) => e.label === '主页顺序');
  if (order && prefs.homeOrder?.length) {
    order.value = '自定义';
    order.children.push({ label: '', separator: true, children: [] }, { label: '恢复默认顺序', symbol: 'arrow.counterclockwise', action: ['reset-module-order'], children: [] });
  }
  for (const option of s.moduleOptions ?? []) {
    if (option.action?.[0] === 'set-module') {
      const on = prefs.visible.includes(option.action[1]);
      option.checked = on;
      option.action = ['set-module', option.action[1], on ? 'false' : 'true'];
    }
  }
  const pages = (s.moduleOptions ?? []).filter((o) => ['外观', '通用', '提醒', '数据'].includes(o.label));
  const settings = pages.flatMap((page) => page.children);
  for (const row of settings) {
    if (row.action?.[0] === 'set-theme') row.checked = row.action[1] === prefs.theme;
    if (row.action?.[0] === 'set-appearance') row.checked = row.action[1] === prefs.appearance;
    if (row.action?.[0] === 'set-collapse') { row.checked = prefs.allowCollapse; row.action = ['set-collapse', prefs.allowCollapse ? 'false' : 'true']; }
  }
  const exporting = settings.find((row) => row.label === '导出用量');
  if (exporting) exporting.value = s.dashboard.rangeLabel;
  return s;
}

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** Asks the panel as the core does in the app: a question event, then the answer the panel sends back. */
let asked = 0;
/** The last minutes of live readings, as the app keeps them (phone.rs): one at each live answer, at least 2 seconds
 *  apart, 400 seconds of them. */
let recentReadings: LiveReading[] = [];
function keepReading(at: number, today: Dashboard) {
  if (recentReadings.length && at - recentReadings.at(-1)!.at < 2) return;
  const providers = today.providers.map((p) => ({ id: p.id, available: p.available, summaryIncluded: p.summaryIncluded, tokens: p.tokens, output: p.output, cost: p.cost,
    ...(p.counted ? { counted: { tokens: p.counted.tokens, output: p.counted.output, cost: p.counted.cost } } : {}) }));
  recentReadings = [...recentReadings.filter((r) => at - r.at <= 400 && r.at <= at), { at, date: today.date, rangeKey: today.rangeKey, providers }];
}
let liveAsked = 0;
/** For the tests (on the window: the page loads this module at an address of its own, ?t=…, a test's import would be
 *  another copy): the live answers asked for, and the readings the app would have kept by now (what the panel opens or
 *  pins with). */
if (typeof window !== 'undefined') {
  (window as unknown as { starmeterFixtures: unknown }).starmeterFixtures = {
    liveAsked: () => liveAsked,
    seedRecent: (readings: LiveReading[]) => { recentReadings = readings; },
    today: () => dashboard('today'),
  };
}
/** The last minutes only, as the app's recent_readings. */
export async function recent(): Promise<{ at: number; history: LiveReading[] }> {
  return { at: Date.now() / 1000, history: recentReadings };
}

/** The live answer (the app's live_now, 网页版's /api/live) from the fixtures: today by tool, creeping up with each
 *  pinned tick, and 会话 as it stands (no turn's start to the second); with `history`, the last minutes kept. */
export async function live(history = false): Promise<LiveAnswer> {
  liveAsked++;
  const [today, shown] = await Promise.all([dashboard('today'), snapshot()]);
  const sessions = shown.entries.find((e) => e.onOpenAction?.[1] === 'sessions');
  // Each running session's turn begun as long ago as its row says (运行中 4 分钟), to the second as the app gives it.
  const at = Date.now() / 1000, turns: Record<string, number> = {};
  for (const row of sessions?.children ?? []) {
    const minutes = row.statusLight === 'new' ? /^运行中(?: (\d+) 分钟)?/.exec(row.detail ?? '') : null;
    if (minutes && row.key) turns[row.key] = at - Number(minutes[1] ?? 0) * 60 - 13;
  }
  const kept = history ? recentReadings : undefined;
  keepReading(at, today);
  return { at, interval: state.pinInterval, dashboard: today, sessions: sessions ? { ...sessions, children: sessions.children.filter((c) => !c.action) } : null, turns, ...(kept ? { history: kept } : {}) };
}

function askPanel(question: Omit<Question, 'id'>): Promise<unknown> {
  const id = ++asked;
  return new Promise((resolve) => {
    const listener = (event: Event) => {
      const detail = (event as CustomEvent<{ id: number; answer: unknown }>).detail;
      if (detail.id !== id) return;
      window.removeEventListener('panel-answer', listener);
      resolve(detail.answer);
    };
    window.addEventListener('panel-answer', listener);
    window.dispatchEvent(new CustomEvent('panel-ask', { detail: { ...question, id } }));
  });
}
const findEntry = (list: Entry[], match: (e: Entry) => boolean): Entry | null => {
  for (const e of list) { if (match(e)) return e; const inner = findEntry(e.children, match); if (inner) return inner; }
  return null;
};

/** The range last asked for, still being read. */
let wanted = 'today';

export async function action(action: string[]): Promise<ActionReceipt> {
  const f = await load(), prefs = state.prefs!;
  const [name, a, b] = action;
  // As the engine sends them: the homepage order in effect, every module in it (the default order after a reset).
  const effective = () => {
    const all = f.entryModules.filter((key): key is string => !!key);
    const chosen = (prefs.homeOrder ?? []).filter((key) => all.includes(key));
    return [...chosen, ...all.filter((key) => !chosen.includes(key))];
  };
  const saved = () => { prefs.revision += 1; changed(); return { status: 'done' as const, preferences: { ...structuredClone(prefs), homeOrder: effective() } }; };
  switch (name) {
    case 'set-range': {
      // As the core does: the range on screen, ticked in the menu, stays until the new one has been read (here a
      // moment, longer for the longer ranges); a range picked meanwhile replaces it.
      wanted = a;
      // ?slow-ranges: three seconds, for a test that acts while one is read and must not have the page change under
      // its pointer meanwhile (FLAKE-1).
      const read = new URLSearchParams(location.search).has('slow-ranges') ? 3000 : a === 'all' || a === '30d' || a === 'month' ? 450 : 250;
      setTimeout(() => {
        if (wanted !== a) return;
        state.range = a;
        state.settling = true;
        changed();
        setTimeout(() => {
          state.settling = false;
          state.pendingFailed = new URLSearchParams(location.search).has('pending-fails');
          changed();
        }, 300);
      }, read);
      return { status: 'done' };
    }
    case 'set-group': state.grouping = a; changed(); return { status: 'done' };
    // 立即刷新: as the engine does, back once the source has been read again (a moment here).
    case 'refresh-now': await wait(600); changed(); return { status: 'done' };
    case 'set-module':
      prefs.visible = b === 'true' ? [...new Set([...prefs.visible, a])] : prefs.visible.filter((v) => v !== a);
      return saved();
    case 'set-collapse': prefs.allowCollapse = a === 'true'; if (prefs.allowCollapse) prefs.expandedProviders = []; return saved();
    case 'set-expanded': prefs.expandedProviders = b === 'true' ? [...new Set([...prefs.expandedProviders, a])].sort() : prefs.expandedProviders.filter((v) => v !== a); return saved();
    case 'set-theme': prefs.theme = a; return saved();
    case 'set-appearance': prefs.appearance = a; return saved();
    case 'reset-modules': prefs.visible = structuredClone(f.snapshot.preferences!.visible); prefs.theme = 'system'; prefs.appearance = 'solid'; return saved();
    case 'move-module': {
      // The whole order from then on, as the engine keeps it: the fixture's rows stand in for the module list.
      const all = f.entryModules.filter((key): key is string => !!key);
      const order = [...(prefs.homeOrder ?? []).filter((key) => all.includes(key)), ...all.filter((key) => !(prefs.homeOrder ?? []).includes(key))]
        .filter((key) => key !== a);
      const at = order.indexOf(action[3]);
      if (at < 0 || a === action[3]) return { status: 'done' };
      order.splice(b === 'before' ? at : at + 1, 0, a);
      prefs.homeOrder = order;
      return saved();
    }
    case 'reset-module-order': prefs.homeOrder = []; return saved();
    case 'refresh-live': state.live += 1; changed(); return { status: 'done' };
    case 'test-api-key': await wait(1200); return { status: 'done' };
    case 'set-subscription-price': {
      const row = findEntry(f.snapshot.entries, (e) => e.action?.[0] === name && e.action[1] === a);
      const current = row?.value?.startsWith('$') ? row.value.slice(1) : '';
      const typed = await askPanel({ kind: 'text', title: '订阅月费', detail: '每月多少美元？用来算本月用量是订阅价的几倍。留空清除。', value: current });
      if (typeof typed !== 'string') return { status: 'done' };
      const value = Number(typed.trim().replace(/^\$/, ''));
      if (typed.trim() && !(value > 0)) { window.dispatchEvent(new CustomEvent('panel-ask', { detail: { kind: 'notice', id: 0, title: '金额无效', detail: '请填写大于 0 的数字（美元），或留空清除。' } })); return { status: 'done' }; }
      if (row) row.value = typed.trim() ? '$' + value.toFixed(2) : '未填写';
      changed();
      return { status: 'done' };
    }
    case 'set-cny-rate': {
      const typed = await askPanel({ kind: 'text', title: '汇率', detail: '1 美元合多少人民币？留空则每天按欧洲央行参考汇率自动更新。', value: '' });
      if (typeof typed === 'string') console.info('[fixtures] rate', typed);
      return { status: 'done' };
    }
    case 'remove-api-key': {
      const yes = await askPanel({ kind: 'confirm', title: '删除这把 Key？', detail: '只删除 Starmeter 自己保存的副本，不影响服务商那边的 Key。', accept: '删除' });
      if (yes === true) console.info('[fixtures] removed', a, b);
      return { status: 'done' };
    }
  }
  if (name === 'set-pin-interval') state.pinInterval = Number(a);
  if (name === 'set-menu-bar') state.menuBar = a;
  if (name === 'set-currency') state.cny = a === 'CNY';
  if (applyChoice(f.snapshot.entries, action) || applyChoice(f.snapshot.moduleOptions ?? [], action)) {
    syncValues(f.snapshot.moduleOptions ?? []);
    changed();
  }
  console.info('[fixtures] action', action);
  return { status: 'done' };
}

const SAMPLE_HISTORY: HistoryItem[] = (() => {
  const base = Math.floor(Date.now() / 1000);
  const old = base - 35 * 86_400;
  return [
    { id: 'magpie:1', ts: base - 15, source: 'magpie', toolName: 'Magpie', agent: 'Claude Desktop', model: 'gemini-4-carbon', effort: 'high', requestedModel: 'google/gemini-4-carbon', provider: 'Google Gemini', account: 'generative', protocol: 'Anthropic -> Chat', auth: 'API', input: 410000, freshInput: 2600, output: 544, cached: 407400, writes: 0, cacheRate: 99.37, cost: 0.048, ms: 17000, ttftMs: 8400, speed: 63.3, status: 200, archived: false },
    { id: 'magpie:2', ts: base - 45, source: 'magpie', toolName: 'Magpie', agent: 'Codex', model: 'gpt-6.1-terra', requestedModel: 'gpt-6.1-terra', provider: 'ChatGPT', account: 'chatgpt.com', protocol: 'Responses · WS', auth: '订阅账号', input: 248000, freshInput: 248, output: 71, cached: 247752, writes: 0, cacheRate: 99.9, cost: 0.014, ms: 2900, ttftMs: 2000, speed: 78.9, status: 200, archived: false },
    { id: 'magpie:3', ts: base - 110, source: 'magpie', toolName: 'Magpie', agent: 'Claude Desktop', model: 'gemini-4-carbon', requestedModel: 'google/gemini-4-carbon', provider: 'Google Gemini', account: 'generative', protocol: 'Anthropic -> Chat', auth: 'API', input: 409000, freshInput: 2300, output: 127, cached: 406700, writes: 0, cacheRate: 99.44, cost: 0.047, ms: 13000, ttftMs: 8000, speed: 25.4, status: 200, archived: false },
    { id: 'claude:4', ts: base - 210, source: 'claude', toolName: 'Claude', agent: 'Claude', model: 'claude-opus-5-5', input: 168000, freshInput: 4200, output: 890, cached: 162000, writes: 1800, cacheRate: 96.43, cost: 0.142, project: 'starmeter', archived: false },
    { id: 'codex:5', ts: base - 360, source: 'codex', toolName: 'ChatGPT', agent: 'ChatGPT', model: 'gpt-5.4', input: 94000, freshInput: 8000, output: 420, cached: 86000, writes: 0, cacheRate: 91.49, cost: 0.029, project: 'starmeter', archived: false },
    { id: 'gemini:6', ts: base - 640, source: 'gemini', toolName: 'Gemini', agent: 'Gemini', model: 'gemini-3-pro', input: 112000, freshInput: 12000, output: 640, cached: 100000, writes: 0, cacheRate: 89.29, cost: 0.036, project: 'starmeter', archived: false },
    { id: 'magpie:7', ts: old, source: 'magpie', toolName: 'Magpie', agent: 'Claude Desktop', model: 'claude-sonnet-5-5', requestedModel: 'anthropic/claude-sonnet-5-5', provider: 'Anthropic', account: 'work', protocol: 'Anthropic', auth: 'API', input: 220000, freshInput: 4000, output: 1120, cached: 216000, writes: 0, cacheRate: 98.18, cost: 0.095, ms: 15200, ttftMs: 3100, speed: 92.6, status: 200, project: 'starmeter', archived: true },
  ];
})();

export async function history(params: HistoryQuery = {}): Promise<HistoryPage> {
  const scope = params.scope ?? 'all';
  const source = params.source && params.source !== 'all' ? params.source : null;
  const q = params.q?.trim().toLowerCase() ?? '';
  const limit = params.limit ?? 50;
  const offset = params.offset ?? 0;
  const filtered = SAMPLE_HISTORY.filter((row) => {
    if (scope === 'recent' && row.archived) return false;
    if (scope === 'archived' && !row.archived) return false;
    if (source && row.source !== source) return false;
    if (params.since !== undefined && row.ts < params.since) return false;
    if (params.until !== undefined && row.ts > params.until) return false;
    if (q) {
      const hay = [row.model, row.requestedModel, row.provider, row.account, row.agent, row.project, row.source, row.toolName].filter(Boolean).join(' ').toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
  const counts = new Map<string, { name: string; count: number }>();
  for (const row of SAMPLE_HISTORY) {
    const prev = counts.get(row.source);
    counts.set(row.source, { name: row.toolName, count: (prev?.count ?? 0) + 1 });
  }
  const ordered = [...filtered].sort((a, b) => b.ts - a.ts || b.id.localeCompare(a.id));
  const paged = params.beforeTs !== undefined
    ? ordered.filter((r) => r.ts < params.beforeTs! || (r.ts === params.beforeTs! && (!params.beforeId || r.id < params.beforeId)))
    : ordered.slice(offset);
  const items = paged.slice(0, limit);
  return {
    items,
    total: filtered.length,
    hotCount: SAMPLE_HISTORY.filter((r) => !r.archived).length,
    archivedCount: SAMPLE_HISTORY.filter((r) => r.archived).length,
    hasMore: paged.length > limit,
    sources: [...counts.entries()].map(([id, v]) => ({ id, name: v.name, count: v.count })),
    lastArchivedAt: Math.floor(Date.now() / 1000) - 3600,
  };
}
