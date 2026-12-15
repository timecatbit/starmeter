// 实时, the homepage's fifth tab (PanelLive.svelte): what the AI is doing now, 正在运行 and 动态, from the app's live_now
// as 网页版 has it. Pinning turns to it and unpinning turns back (unless another was picked meanwhile); the five tabs
// on one line in every language and look; the keyboard walks all five; unpinned it is never blank.
import { expect, test, type Page } from '@playwright/test';
import { toHant } from '../ui/src/lib/hant';
import { cutWords } from './textFits';

const errors: string[] = [];
test.beforeEach(({ page }) => {
  errors.length = 0;
  page.on('pageerror', (error) => errors.push(String(error)));
});
test.afterEach(() => expect(errors).toEqual([]));

async function open(page: Page, init: { lang?: string; style?: string } = {}) {
  await page.addInitScript(({ lang, style }) => {
    if (lang) localStorage.setItem('starmeter.language', lang);
    if (style) localStorage.setItem('starmeter.style', style);
  }, init);
  await page.goto('/');
  await expect(page.locator('.dashboard')).toBeVisible();
  await page.waitForTimeout(300);
}
const radio = (page: Page, name: string) => page.getByRole('radiogroup', { name: /卡片分组|Card grouping|卡片分組/ }).getByRole('radio', { name, exact: true });

test('pinned, the homepage turns to 实时: the sessions at work and what happened; unpinned, back to the tab it showed', async ({ page }) => {
  await open(page);
  await expect(radio(page, '工具')).toHaveAttribute('aria-checked', 'true');
  await page.getByRole('button', { name: '钉住面板', exact: true }).click();
  await expect(radio(page, '实时')).toHaveAttribute('aria-checked', 'true');
  const live = page.locator('.panel-live');
  await expect(live.locator('.live-session')).toHaveCount(3);
  await expect(live.locator('.live-session').first().getByTitle('推理强度 · xhigh')).toBeVisible();
  await expect(live.locator('.live-session .title').first()).toHaveText('重做设置页的分段控件');
  await expect(live.locator('.live-session .clock').first()).toHaveText(/^\d+:\d\d$/);
  await expect(live.locator('.live-session .spent').first()).toHaveText(/^本轮 .+ Token · \$/);
  // Each pinned tick adds to today: what happened comes in at the top.
  await expect.poll(() => live.locator('.event').count(), { timeout: 10_000 }).toBeGreaterThan(1);
  await expect(live.locator('.event .what').first()).toHaveText(/^\+[\d.]+K Token/);
  // The strip of the fourth round is gone: 实时 is where it is.
  await expect(page.locator('.pinned-now')).toHaveCount(0);
  await page.getByRole('button', { name: '取消钉住面板', exact: true }).click();
  await expect(radio(page, '工具')).toHaveAttribute('aria-checked', 'true');
});

test('the six tabs spread across the row, the first at its left and the last at its right, the same room between, in every language and look, pinned and at any width', async ({ page }) => {
  const spread = async (tab: Page, what: string) => {
    const seen = await tab.evaluate(() => {
      const row = document.querySelector('.tabs')!.getBoundingClientRect();
      return { row: { left: row.left, right: row.right }, tabs: [...document.querySelectorAll('.tabs .tab')].map((b) => {
        const r = b.getBoundingClientRect(); return { top: r.top, left: r.left, right: r.right, wraps: b.scrollWidth > b.clientWidth + 1 }; }) };
    });
    expect(seen.tabs.length, what).toBe(6);
    for (const t of seen.tabs) { expect(t.top, what).toBe(seen.tabs[0].top); expect(t.wraps, what).toBe(false); }
    expect(seen.tabs[0].left - seen.row.left, what).toBeCloseTo(8, 0);
    expect(seen.row.right - seen.tabs[5].right, what).toBeCloseTo(8, 0);
    const gaps = seen.tabs.slice(1).map((t, i) => t.left - seen.tabs[i].right);
    for (const g of gaps) expect(Math.abs(g - gaps[0]), what).toBeLessThan(0.5);
    expect(gaps[0], what).toBeGreaterThan(2);
    // The pill under the chosen tab, as wide as it.
    const pill = await tab.locator('.tabs .pill').boundingBox(), chosen = await tab.locator('.tabs .tab.chosen').boundingBox();
    expect(Math.abs(pill!.x - chosen!.x), what).toBeLessThan(0.5);
    expect(Math.abs(pill!.width - chosen!.width), what).toBeLessThan(0.5);
  };
  for (const init of [{}, { lang: 'en' }, { lang: 'zh-Hant' }, { style: 'sketch' }, { lang: 'en', style: 'sketch' }]) {
    const tab = Object.keys(init).length ? await page.context().newPage() : page;
    await open(tab, init);
    await spread(tab, JSON.stringify(init));
    if (tab !== page) await tab.close();
  }
  // Pinned (实时 chosen, the pill slid to it), then made wider at the corner: still spread, end to end.
  await page.getByRole('button', { name: '钉住面板', exact: true }).click();
  await expect(radio(page, '实时')).toHaveAttribute('aria-checked', 'true');
  await page.waitForTimeout(400);
  await spread(page, 'pinned');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-resized', { detail: { width: 440, height: 700 } })));
  await expect(page.locator('.window')).toHaveCSS('width', '440px');
  await page.waitForTimeout(400);
  await spread(page, 'pinned at 440');
});

test('the arrows walk all six tabs, 实时 and 历史 among them, and Tab leaves the group', async ({ page }) => {
  await open(page);
  await radio(page, '会话').click();
  await radio(page, '会话').focus();
  await page.keyboard.press('ArrowRight');
  await expect(radio(page, '实时')).toHaveAttribute('aria-checked', 'true');
  await expect(radio(page, '实时')).toBeFocused();
  await expect(page.locator('.panel-live')).toBeVisible();
  await page.keyboard.press('ArrowRight');
  await expect(radio(page, '历史')).toHaveAttribute('aria-checked', 'true');
  await expect(radio(page, '历史')).toBeFocused();
  await expect(page.locator('.panel-history')).toBeVisible();
  await page.keyboard.press('ArrowRight');
  await expect(radio(page, '工具')).toBeFocused();
  await page.keyboard.press('End');
  await expect(radio(page, '历史')).toBeFocused();
  await expect(radio(page, '工具')).toHaveAttribute('tabindex', '-1');
  await page.keyboard.press('Tab');
  await expect(page.getByRole('radiogroup', { name: '卡片分组' }).locator(':focus')).toHaveCount(0);
});

test('unpinned, 实时 is never blank: the sessions running, and what happened or a line saying none yet', async ({ page }) => {
  await open(page);
  await radio(page, '实时').click();
  const live = page.locator('.panel-live');
  await expect(live.locator('.head').first()).toHaveText(/正在运行/);
  await expect(live.locator('.live-session')).toHaveCount(3);
  await expect(live.locator('.quiet')).toHaveText('等下一笔请求…');
  // Not kept for the next opening: the panel opens on the homepage's 工具.
  await page.reload();
  await expect(radio(page, '工具')).toHaveAttribute('aria-checked', 'true');
});

test('pinned, 实时 cuts no words: titles far too long for a line, an hour and more into their turns, in every language and look, narrow and wide', async ({ page }) => {
  test.setTimeout(180_000);
  const long = { zh: '重新设计设置页里的分段控件，补齐键盘导航、读屏标签以及深浅两种主题下的对比度检查', en: 'Rework the settings page segmented control with keyboard navigation, screen reader labels and contrast checks' };
  const found: string[] = [];
  for (const lang of ['zh', 'en', 'zh-Hant']) for (const style of ['standard', 'sketch']) for (const width of [360, 480]) {
    const tab = await page.context().newPage();
    tab.on('pageerror', (error) => errors.push(String(error)));
    // Two sessions with long titles (one in Chinese, one in English), every running turn 83 minutes in.
    await tab.route('**/fixtures/default.json*', async (route) => {
      const response = await route.fetch();
      const text = (await response.text()).replaceAll('重做设置页的分段控件', long.zh).replaceAll('修订论文的评估章节', long.en)
        .replace(/运行中( \d+ 分钟)?/g, '运行中 83 分钟');
      await route.fulfill({ response, body: text });
    });
    await open(tab, { lang, style });
    await tab.getByRole('button', { name: /^(钉住面板|Pin the panel|釘住面板)$/ }).click();
    await expect(tab.locator('.panel-live .live-session')).toHaveCount(3);
    await tab.evaluate((w) => window.dispatchEvent(new CustomEvent('panel-resized', { detail: { width: w, height: 760 } })), width);
    await tab.waitForTimeout(600);
    const where = `${lang} ${style} ${width}`;
    await expect(tab.locator('.panel-live .live-session .title').first(), where).toHaveText(lang === 'zh-Hant' ? toHant(long.zh) : long.zh);
    await expect(tab.locator('.panel-live .live-session .clock').first(), where).toHaveText(/^1:23:\d\d$/);
    // Each clock whole, right of its title (cut short before it), never under it.
    const clocks = await tab.locator('.panel-live .live-session').evaluateAll((rows) => rows.map((row) => {
      const box = row.getBoundingClientRect(), title = row.querySelector('.title')!.getBoundingClientRect(), clock = row.querySelector('.clock')!;
      const time = clock.getBoundingClientRect();
      return { inside: time.left >= box.left && time.right <= box.right + 0.5 && time.width > 0, apart: time.left >= title.right - 0.5, whole: clock.scrollWidth <= clock.clientWidth + 0.5 };
    }));
    expect(clocks, where).toEqual(clocks.map(() => ({ inside: true, apart: true, whole: true })));
    found.push(...(await cutWords(tab, '.panel-live')).map((line) => `${where} · ${line}`));
    await tab.close();
  }
  expect(found).toEqual([]);
});

/** The last minutes the app would have kept by now (fixtureBackend's seedRecent): today's figures, each tool's output
 *  `rise(id, secondsAgo)` lower the further back, a reading every 2 seconds over `span` seconds (none in `gap`). */
async function seed(page: Page, span: number, rise: { id: string; tokens: number; output: number }, gap: [number, number] | null = null, jump = 0) {
  await page.evaluate(async ({ span, rise, gap, jump }) => {
    const f = (window as unknown as { starmeterFixtures: { today: () => Promise<import('../ui/src/lib/types').Dashboard>; seedRecent: (r: unknown[]) => void } }).starmeterFixtures;
    const base = await f.today();
    const now = Date.now() / 1000, readings = [];
    for (let ago = span; ago >= 2; ago -= 2) {
      if (gap && ago < gap[0] && ago > gap[1]) continue;
      // Before the gap the work stood `jump` lower too: what the gap added, at moments unknown.
      const back = ago / 2 + (gap && ago >= gap[0] ? jump : 0);
      readings.push({ at: now - ago, date: base.date, rangeKey: base.rangeKey,
        providers: base.providers.map((p) => ({ id: p.id, available: p.available, summaryIncluded: p.summaryIncluded, cost: p.cost,
          tokens: p.tokens - (p.id === rise.id ? back * rise.tokens : 0), output: p.output - (p.id === rise.id ? back * rise.output : 0) })) });
    }
    f.seedRecent(readings);
  }, { span, rise, gap, jump });
}
const asked = (page: Page) => page.evaluate(() => (window as unknown as { starmeterFixtures: { liveAsked: () => number } }).starmeterFixtures.liveAsked());

test('实时 opens with what happened in the last minutes, and reads only while the panel is on screen: closed, it is back on 工具 (STAGE-11)', async ({ page }) => {
  await open(page);
  await seed(page, 60, { id: 'claude', tokens: 5000, output: 50 });
  await radio(page, '实时').click();
  const live = page.locator('.panel-live');
  // At once, before a tick of its own: 动态 from the minutes the app kept while 实时 wasn't open (its newest twelve,
  // none folded away).
  await expect(live.locator('.event')).toHaveCount(12, { timeout: 1500 });
  await expect(live.getByRole('button', { name: /^查看全部/ })).toHaveCount(0);
  await expect(live.locator('.event .what').first()).toHaveText(/^\+5(\.0)?K Token/);
  // Closed: back on the homepage's 工具 while hidden (the next opening shows it at once, with no jump from 实时), 实时
  // gone with it and nothing more asked.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-closed')));
  await expect(radio(page, '工具')).toHaveAttribute('aria-checked', 'true');
  await expect(live).toHaveCount(0);
  const closed = await asked(page);
  await page.waitForTimeout(4500);
  expect(await asked(page)).toBe(closed);
  // Open again: on 工具 (nothing of 实时 read); 实时 picked, asked at once, the clock going.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-opened', { detail: { modules: false, maxHeight: 900 } })));
  await expect(radio(page, '工具')).toHaveAttribute('aria-checked', 'true');
  await page.waitForTimeout(500);
  expect(await asked(page)).toBe(closed);
  await radio(page, '实时').click();
  await expect.poll(() => asked(page), { timeout: 1500 }).toBeGreaterThan(closed);
  const clock = live.locator('.live-session .clock').first();
  await expect(clock).toBeVisible();
  const shown = await clock.textContent();
  await expect(clock).not.toHaveText(shown!, { timeout: 2500 });
});

test('实时\'s 动态 shows its newest twelve, none folded away; pinned, the panel fits down to the third, the rest a scroll away', async ({ page }) => {
  // 用户：你默认显示12个动作就很好，我只是想你pin住的时候整个画面高度，显示三个就好。实时这里不用折叠。
  await open(page);
  await seed(page, 60, { id: 'claude', tokens: 5000, output: 50 });
  // Pinned: 实时, and a reading every couple of seconds, each adding to 动态.
  await page.getByRole('button', { name: '钉住面板', exact: true }).click();
  await expect(radio(page, '实时')).toHaveAttribute('aria-checked', 'true');
  const live = page.locator('.panel-live');
  await expect(live.locator('.event')).toHaveCount(12, { timeout: 2000 });
  await expect(live.getByRole('button', { name: /^查看全部|^收起/ })).toHaveCount(0);
  // The pinned panel, fitted (as it is when pinned), shows down to the third happening's foot: the third whole, the
  // fourth below what is seen.
  // (Measured once it stands still: a reading every couple of seconds slides a new one in at the top.)
  const edges = () => page.evaluate(() => {
    const seen = document.querySelector('.view .scroller')!.getBoundingClientRect(), rows = document.querySelectorAll('.panel-live .event');
    return { seen: Math.round(seen.bottom), third: Math.round(rows[2].getBoundingClientRect().bottom), fourth: Math.round(rows[3].getBoundingClientRect().top) };
  });
  await expect(async () => {
    const first = await edges();
    await page.waitForTimeout(400);
    expect(await edges()).toEqual(first);
    expect(first.third).toBeLessThanOrEqual(first.seen + 1);
    expect(first.fourth).toBeGreaterThanOrEqual(first.seen - 1);
  }).toPass({ timeout: 8000 });
  // More come in at each reading: still twelve.
  const top = await live.locator('.event').first().textContent();
  await expect.poll(async () => live.locator('.event').first().textContent(), { timeout: 8000 }).not.toBe(top);
  await expect(live.locator('.event')).toHaveCount(12);
});

test('started hidden (the app at login), nothing is read until the panel is opened and 实时 picked (STAGE-11)', async ({ page }) => {
  // ?hidden: the browser's stand-in for the app's window not yet on screen (info().visible false).
  await page.goto('/?hidden');
  await expect(page.locator('.dashboard')).toBeAttached();
  await page.waitForTimeout(3500);
  expect(await asked(page)).toBe(0);
  // The star clicked: the panel opened on the homepage's 工具; 实时 picked, it reads at once and its clocks go.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-opened', { detail: { modules: false, maxHeight: 900 } })));
  await expect(radio(page, '工具')).toHaveAttribute('aria-checked', 'true');
  expect(await asked(page)).toBe(0);
  await radio(page, '实时').click();
  await expect.poll(() => asked(page), { timeout: 1500 }).toBeGreaterThan(0);
  const live = page.locator('.panel-live');
  await expect(live.locator('.live-session')).toHaveCount(3);
  const clock = await live.locator('.live-session .clock').first().textContent();
  await expect(live.locator('.live-session .clock').first()).not.toHaveText(clock!, { timeout: 2500 });
});

test('pinned again while the live line still zooms out, it zooms back in and stays live (STAGE-16)', async ({ page }) => {
  await open(page);
  await seed(page, 50, { id: 'claude', tokens: 2000, output: 50 });
  const pin = page.getByRole('button', { name: '钉住面板', exact: true }), unpin = page.getByRole('button', { name: '取消钉住面板', exact: true });
  await pin.click();
  const canvas = page.locator('canvas.live');
  await expect.poll(async () => Number(await canvas.getAttribute('data-samples')), { timeout: 1500 }).toBeGreaterThan(20);
  await page.waitForTimeout(900);
  await unpin.click();
  await page.waitForTimeout(250);
  await pin.click();
  // Well past the 750 ms the zoom out takes: still the live line, its modes back, and readings still coming in.
  await page.waitForTimeout(1500);
  await expect(canvas).toBeVisible();
  await expect(page.getByRole('radiogroup', { name: '实时图显示' })).toBeVisible();
  const samples = Number(await canvas.getAttribute('data-samples'));
  await expect.poll(async () => Number(await canvas.getAttribute('data-samples')), { timeout: 6000 }).toBeGreaterThan(samples);
  await expect(canvas).toBeVisible();
});

test('pinned on 昨天, the live line has none of the minutes kept from today: flat from the start, no speed (STAGE-17)', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: /统计范围/ }).click();
  await page.getByRole('option', { name: '昨天', exact: true }).click();
  await expect(page.locator('.summary')).toContainText('昨天');
  await page.waitForTimeout(600);
  // Fifty seconds of Claude writing today: what the app kept, all of it today's.
  await seed(page, 50, { id: 'claude', tokens: 2000, output: 50 });
  await page.getByRole('button', { name: '钉住面板', exact: true }).click();
  const canvas = page.locator('canvas.live');
  await expect(canvas).toBeVisible();
  await page.waitForTimeout(800);
  expect(Number(await canvas.getAttribute('data-samples'))).toBeLessThan(5);
  expect(Number(await canvas.getAttribute('data-rate') ?? 0)).toBe(0);
});

test('pinned, the live line opens with the last minutes the app kept: its speed at once, and a gap in them no burst', async ({ page }) => {
  await open(page);
  // Fifty seconds of Claude writing 25 tokens a second.
  await seed(page, 50, { id: 'claude', tokens: 2000, output: 50 });
  await page.getByRole('button', { name: '钉住面板', exact: true }).click();
  const canvas = page.locator('canvas.live');
  // The first frames already have the minutes: the readings, and a speed (not 0, not waiting a minute for it).
  await expect.poll(async () => Number(await canvas.getAttribute('data-samples')), { timeout: 1200 }).toBeGreaterThan(20);
  // 25 a second written, read as an instant rate (PERF-10: each reading's output lands at once and eases off): about 25,
  // more just after a reading lands. Not a burst: the minutes replayed whole would read as tens of thousands.
  const steady = Number(await canvas.getAttribute('data-rate'));
  expect(steady).toBeGreaterThan(10);
  expect(steady).toBeLessThan(60);
  await page.getByRole('button', { name: '取消钉住面板', exact: true }).click();
  await page.waitForTimeout(800);
  // A gap of a minute and a half, after which 600,000 more output had been written at moments unknown: not a speed.
  await seed(page, 140, { id: 'claude', tokens: 2000, output: 50 }, [110, 20], 12_000);
  await page.getByRole('button', { name: '钉住面板', exact: true }).click();
  await expect.poll(async () => Number(await canvas.getAttribute('data-samples')), { timeout: 1200 }).toBeGreaterThan(10);
  await page.waitForTimeout(300);
  // The 600,000 taken as a speed would read ~200,000 a second (with RATE_TAU = 3s, normal live ticks peak under 150).
  expect(Number(await canvas.getAttribute('data-rate'))).toBeLessThan(150);
});

test('pinned, the live line\'s end keeps its halo and ring inside the canvas, narrow and wide', async ({ page }) => {
  await open(page);
  await seed(page, 50, { id: 'claude', tokens: 2000, output: 50 });
  await page.getByRole('button', { name: '钉住面板', exact: true }).click();
  const canvas = page.locator('canvas.live');
  for (const width of [360, 480]) {
    await page.evaluate((w) => window.dispatchEvent(new CustomEvent('panel-resized', { detail: { width: w, height: 760 } })), width);
    for (let i = 0; i < 12; i++) {
      await page.waitForTimeout(250);
      const tip = await canvas.getAttribute('data-tip');
      if (!tip) continue;
      const [x, y, w, h] = tip.split(',').map(Number);
      // The halo (5) and the ring a reading sends out (10).
      expect(y - 10, tip).toBeGreaterThanOrEqual(0);
      expect(y + 10, tip).toBeLessThanOrEqual(h);
      expect(x + 10, tip).toBeLessThanOrEqual(w);
    }
  }
});

test('查看全部 history stops at the viewport, ignores a late page after folding and retries a failed page', async ({ page }) => {
  await page.setViewportSize({ width: 560, height: 740 });
  await open(page);
  await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const sample = await backend.history({ limit: 1 });
    const all = Array.from({ length: 51 }, (_, i) => ({ ...sample.items[0], id: 'item-' + i, ts: 800 - i }));
    let first = true;
    let tails = 0;
    backend.history = async ({ limit, beforeTs }) => {
      if (first) {
        first = false;
        throw new Error('read unavailable');
      }
      if (beforeTs != null) {
        document.body.dataset.tails = String(++tails);
        if (tails === 1) await new Promise(resolve => window.addEventListener('test-resume', resolve, { once: true }));
        if (tails === 2) throw new Error('temporary failure');
      }
      const rest = beforeTs == null ? all : all.filter(row => row.ts < beforeTs);
      return { ...sample, items: rest.slice(0, limit), total: all.length, hasMore: rest.length > limit };
    };
  });
  await radio(page, '历史').click();
  const history = page.locator('.panel-history');
  await expect(history.getByRole('status')).toHaveText('读取失败');
  await history.getByRole('button', { name: '重试' }).click();
  const more = history.getByRole('button', { name: '查看全部 51 条记录' });
  const fold = history.getByRole('button', { name: '收起' });
  const rows = history.locator('.row');
  await more.click();
  await expect(page.locator('body')).toHaveAttribute('data-tails', '1');
  await fold.click();
  await page.evaluate(() => window.dispatchEvent(new Event('test-resume')));
  await expect(rows).toHaveCount(5);
  await more.click();
  await history.getByRole('button', { name: '重试' }).click();
  await expect(rows).toHaveCount(25);
  await expect(fold).toBeInViewport();
  await rows.last().scrollIntoViewIfNeeded();
  await expect(rows).toHaveCount(45);
  await rows.last().scrollIntoViewIfNeeded();
  await expect(rows).toHaveCount(51);
  await fold.click();
  await expect(rows).toHaveCount(5);
  await expect(more).toBeInViewport();
});

test('reading an older request survives a full page of new arrivals until I choose to see them', async ({ page }) => {
  await page.setViewportSize({ width: 440, height: 560 });
  await open(page);
  await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const sample = await backend.history({ limit: 1 });
    backend.history = async ({ limit, beforeTs }) => {
      const count = 90 + Number(document.body.dataset.incoming ?? 0);
      const rows = Array.from({ length: count }, (_, i) => ({
        ...sample.items[0], id: 'id-' + (count - i), ts: count - i, model: 'call-' + (count - i),
      }));
      const older = beforeTs == null ? rows : rows.filter(row => row.ts < beforeTs);
      return { ...sample, items: older.slice(0, limit), total: count, hasMore: older.length > limit };
    };
  });
  await radio(page, '历史').click();
  const log = page.locator('.panel-history');
  await log.getByRole('button', { name: '查看全部 90 条记录' }).click();
  const request = log.locator('.head').filter({ hasText: 'call-72' });
  await request.evaluate(el => el.scrollIntoView({ block: 'center' }));
  await request.click();
  const top = await request.evaluate(el => el.getBoundingClientRect().top);
  await page.evaluate(() => { document.body.dataset.incoming = '28'; });
  const latest = log.getByRole('button', { name: /查看新记录/ });
  await expect(latest).toBeVisible({ timeout: 9500 });
  await expect(latest).toBeInViewport();
  await expect(request).toHaveAttribute('aria-expanded', 'true');
  expect(await request.evaluate(el => el.getBoundingClientRect().top)).toBeCloseTo(top, 0);
  await latest.click();
  await expect(log.locator('.head').first()).toContainText('call-118');
  await expect(log.locator('.head').first()).toBeInViewport({ ratio: 1 });
  await expect(latest).toHaveCount(0);
  await log.getByRole('button', { name: '收起' }).click();
  await expect(log.locator('.head')).toHaveCount(5);
});

test('filtered history loads on the first click and retires a duplicate when gateway data arrives', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const path = '/src/lib/backend.ts';
    const { backend } = await import(/* @vite-ignore */ path);
    const sample = await backend.history({ limit: 1 });
    const rows = Array.from({ length: 23 }, (_, i) => ({
      ...sample.items[0], id: 'r' + i, source: 'claude', model: 'test-model-' + i, effort: null, ts: 500 - i,
    }));
    backend.history = async ({ limit, beforeTs }: { limit: number; beforeTs?: number }) => {
      const all = rows.slice(document.body.dataset.dedup ? 1 : 0);
      const rest = beforeTs == null ? all : all.filter(r => r.ts < beforeTs);
      return { ...sample, items: rest.slice(0, limit), total: all.length, hasMore: rest.length > limit };
    };
  });
  await radio(page, '历史').click();
  const history = page.locator('.panel-history');
  await history.getByRole('button', { name: 'Claude', exact: true }).click();
  await expect(history.locator('.row')).toHaveCount(20);
  await history.getByRole('button', { name: /^查看全部/ }).click();
  await expect(history.locator('.row')).toHaveCount(23);
  await history.locator('.row .head').last().click();
  await page.evaluate(() => { document.body.dataset.dedup = 'yes'; });
  await expect(history.locator('.meta')).toContainText('共 22 条', { timeout: 9500 });
  await expect(history.locator('.row')).toHaveCount(22);
  await expect(history.locator('.row .model').first()).toHaveText('test-model-1');
  await expect(history.locator('.row .head').last()).toHaveAttribute('aria-expanded', 'true');
  await history.getByRole('button', { name: '收起' }).click();
  await expect(history.locator('.row')).toHaveCount(20);
  await expect(history.getByRole('button', { name: '查看全部 22 条记录' })).toBeInViewport();
});

test('历史 tab in desktop panel shows 5 rows by default, expands details, filters archive, and loads more', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 960 });
  await open(page);
  await radio(page, '历史').click();
  const history = page.locator('.panel-history');
  await expect(history).toBeVisible();
  await expect(history.locator('.row')).toHaveCount(5);
  await expect(history.locator('.row').first().getByTitle('推理强度 · high')).toBeVisible();
  await expect(history.locator('.row').nth(1).locator('.effort')).toHaveCount(0);
  await history.locator('.row .head').first().click();
  await expect(history.locator('.row .detail').first()).toContainText('Google Gemini');
  await expect(history.locator('.row .detail').first()).toContainText('63 token/秒');
  await history.getByRole('button', { name: /^查看全部/ }).click();
  await expect(history.locator('.row')).toHaveCount(7);
  await history.getByRole('button', { name: '收起' }).click();
  await expect(history.locator('.row')).toHaveCount(5);
  await expect(history.getByRole('button', { name: '查看全部 7 条记录' })).toHaveAttribute('aria-expanded', 'false');
  await history.getByRole('button', { name: '已归档', exact: true }).click();
  await expect(history.locator('.row')).toHaveCount(1);
  await expect(history.locator('.row .model').first()).toHaveText('claude-sonnet-5-5');
});

test('LIVE-HOLD-1 & LIVE-HOLD-2: chronological real-time polling at 2.1s/5.2s never dips between polls, turn 2 ramps immediately, and turn-end batch flush stays visible on stop', async ({ page }) => {
  await open(page);
  const res = await page.evaluate(async () => {
    const liveModPath = '/src/lib/live.ts';
    const { LiveFeed } = await import(/* @vite-ignore */ liveModPath);
    const dash = (output: number) => ({
      date: '2026-12-01',
      rangeKey: 'today',
      rangeLabel: '今天',
      dates: ['15:00'],
      providers: [{
        id: 'claude', name: 'Claude', available: true, summaryIncluded: true,
        tokens: output * 10, output, cost: output * 0.0001, requests: 1, history: [output * 10],
      }],
    });
    const t0 = 1_760_000_000_000;

    // 1) Chronological 5.2s+jitter & skipped beat at 20 tok/s, queried every 0.1s BEFORE future readings arrive!
    const feed5s = new LiveFeed();
    feed5s.intervalMs = 5_000;
    const ticks5s: [number, number][] = [
      [0, 0],
      [5_200, 104],
      [10_400, 208],
      [15_600, 312],
      [26_000, 520], // 10.4s skipped beat
      [31_200, 624],
    ];
    const rates5s: number[] = [];
    for (let i = 0; i < ticks5s.length; i++) {
      const [ms, out] = ticks5s[i];
      feed5s.add(dash(out), t0 + ms);
      if (i >= 2) {
        const nextMs = i + 1 < ticks5s.length ? ticks5s[i + 1][0] : ms + 4_000;
        for (let t = ms; t < nextMs; t += 100) rates5s.push(feed5s.rate(t0 + t) ?? -1);
      }
    }

    // 2) Chronological 2.1s cadence at 25 tok/s, queried every 0.1s BEFORE future readings arrive!
    const feed2s = new LiveFeed();
    feed2s.intervalMs = 2_000;
    const rates2s: number[] = [];
    for (let k = 0; k <= 10; k++) {
      const ms = k * 2_100;
      feed2s.add(dash(k * 52.5), t0 + ms);
      if (k >= 2) {
        for (let t = ms; t < ms + 2_100; t += 100) rates2s.push(feed2s.rate(t0 + t) ?? -1);
      }
    }

    // 3) Multi-turn warm-up: Turn 1 at 100 tok/s -> 40s pause -> Turn 2 at 100 tok/s must reach 100 tok/s by 4s!
    const turns = new LiveFeed();
    turns.intervalMs = 2_000;
    let total = 0;
    let turn1At4s = 0;
    let turn2At4s = 0;
    for (let s = 0; s <= 12; s += 2) {
      if (s > 0) total += 200;
      turns.add(dash(total), t0 + s * 1000);
      if (s === 4) turn1At4s = turns.rate(t0 + s * 1000) ?? 0;
    }
    for (let s = 14; s <= 52; s += 2) {
      turns.add(dash(total), t0 + s * 1000);
    }
    const quietRate = turns.rate(t0 + 52_000) ?? -1;
    for (let s = 54; s <= 64; s += 2) {
      total += 200;
      turns.add(dash(total), t0 + s * 1000);
      if (s === 56) turn2At4s = turns.rate(t0 + s * 1000) ?? 0;
    }

    // 4) Turn-end flush arriving on the SAME refresh as `markStopped`: 15,000 tokens must peak well above 2,000 tokens!
    const runTurnEnd = (finalDelta: number) => {
      const f = new LiveFeed();
      let acc = 0;
      for (let s = 0; s <= 18; s += 2) {
        if (s > 0) acc += 40; // 20 tok/s steady
        f.add(dash(acc), t0 + s * 1000);
      }
      acc += finalDelta;
      f.add(dash(acc), t0 + 20_000);
      f.markStopped(t0 + 20_000, 'claude');
      const grid: number[] = [];
      for (let t = 0; t <= 24_000; t += 500) grid.push(t0 + t);
      const curve = f.smoothRates(grid);
      return { peak: Math.max(...curve), end: curve[curve.length - 1] };
    };
    const end2k = runTurnEnd(2_000);
    const end15k = runTurnEnd(15_000);

    // 5) 30s standby replay stays smooth at 20 tok/s across the full span.
    const standby = new LiveFeed();
    standby.history = 300_000;
    standby.add(dash(0), t0, false, false);
    standby.add(dash(600), t0 + 30_000, false, true);
    standby.add(dash(1200), t0 + 60_000, false, true);
    standby.add(dash(1800), t0 + 90_000, false, true);
    const probes = [5, 15, 25, 35, 45, 55, 65, 75, 85].map((s) => t0 + s * 1000);
    const standbyRates: (number | null)[] = standby.rateSeries(probes);

    return {
      min5s: Math.min(...rates5s), max5s: Math.max(...rates5s),
      min2s: Math.min(...rates2s), max2s: Math.max(...rates2s),
      turn1At4s, quietRate, turn2At4s,
      end2k, end15k, standbyRates,
    };
  });
  expect(res.min5s).toBeGreaterThan(19.5);
  expect(res.max5s).toBeLessThan(20.5);
  expect(res.min2s).toBeGreaterThan(24.5);
  expect(res.max2s).toBeLessThan(25.5);
  expect(res.turn1At4s).toBeCloseTo(100, 0);
  expect(res.quietRate).toBe(0);
  expect(res.turn2At4s).toBeCloseTo(100, 0);
  expect(res.end15k.peak).toBeGreaterThan(res.end2k.peak * 1.8);
  expect(res.end15k.peak).toBeGreaterThan(220);
  expect(res.end15k.peak).toBeLessThan(500);
  expect(res.end15k.end).toBe(0);
  for (const r of res.standbyRates) {
    expect(r).not.toBeNull();
    expect(r!).toBeGreaterThan(18);
    expect(r!).toBeLessThan(22);
  }
});

test('stickyRateCeiling rises for taller peaks, locks while winding down, gently recovers in long active sessions, and resets once flat', async ({ page }) => {
  await open(page);
  const res = await page.evaluate(async () => {
    const curveModPath = '/src/lib/liveCurve.ts';
    const { stickyRateCeiling } = await import(/* @vite-ignore */ curveModPath);
    const high = stickyRateCeiling(4, 200, 4);
    return {
      high,
      afterSmallResting: stickyRateCeiling(high, 40, 4, false, 10_000, 250),
      afterTailResting: stickyRateCeiling(high, 3, 4, false, 10_000, 250),
      afterLongActive: stickyRateCeiling(high, 40, 4, true, 10_000, 250),
      afterFlat: stickyRateCeiling(high, 0, 4, false, 0, 250),
    };
  });
  expect(res.high).toBeGreaterThanOrEqual(200);
  expect(res.afterSmallResting).toBe(res.high);
  expect(res.afterTailResting).toBe(res.high);
  expect(res.afterLongActive).toBeLessThan(res.high);
  expect(res.afterLongActive).toBeGreaterThan(40);
  expect(Number.isInteger(res.afterLongActive)).toBe(true);
  expect(res.afterFlat).toBe(4);
});

test('large turn-end batch flushes never spike to 5000+ Token/s, 5s hold drops cleanly by +6s, and fast steady streams stay exact', async ({ page }) => {
  await open(page);
  const res = await page.evaluate(async () => {
    const liveModPath = '/src/lib/live.ts';
    const { LiveFeed } = await import(/* @vite-ignore */ liveModPath);
    const dash = (output: number) => ({
      date: '2026-12-01',
      rangeKey: 'today',
      rangeLabel: '今天',
      dates: ['16:00'],
      providers: [{
        id: 'claude', name: 'Claude', available: true, summaryIncluded: true,
        tokens: output * 10, output, cost: output * 0.0001, requests: 1, history: [output * 10],
      }],
    });
    const t0 = 1_760_000_000_000;

    // 1) Large 15,000-token thinking turn flushing 2s after a prior step must NOT divide by 2s (7,500 tok/s) or 5s (3,000 tok/s).
    const burst = new LiveFeed();
    burst.add(dash(0), t0);
    burst.add(dash(200), t0 + 2_000);
    burst.add(dash(15_200), t0 + 4_000);
    const burstPeak = burst.rate(t0 + 5_000) ?? 0;

    // 2) Single 1,100-token reply holds steady at 200 Token/s across the 5.5s hold and drops to 0 by +6s.
    const single = new LiveFeed();
    single.add(dash(0), t0);
    single.add(dash(0), t0 + 8_000);
    single.add(dash(1_100), t0 + 10_000);
    const at12s = single.rate(t0 + 12_000) ?? 0;
    const at15s = single.rate(t0 + 15_000) ?? 0;
    const at16s = single.rate(t0 + 16_000) ?? 0;

    // 3) Fast steady 300 tok/s stream (600 tokens every 2s) stays exact at 300 tok/s without overlap oscillation.
    const fast = new LiveFeed();
    for (let k = 0; k <= 10; k++) fast.add(dash(k * 600), t0 + k * 2_000);
    const fastRate = fast.rate(t0 + 20_000) ?? 0;
    const fastMid = fast.rate(t0 + 19_000) ?? 0;

    // 4) 5s polling cadence uses max(5s, 2*5s + 1.5s) = 11.5s hold so a 5s beat + jitter never flashes 0.
    const slow = new LiveFeed();
    slow.intervalMs = 5_000;
    slow.add(dash(0), t0);
    slow.add(dash(1_000), t0 + 5_000);
    const slowAt11s = slow.rate(t0 + 11_000) ?? 0;
    const slowAt17s = slow.rate(t0 + 17_000) ?? 0;

    // 5) LIVE-RATE-2 & LIVE-RATE-3: a small 100-token flush followed 2s later by a 2,000-token reply spreads over the
    //    5.5s hold (~382 tok/s overlaid) instead of overstating to 1000 tok/s; a second 2,000-token tick then reads ~1000 tok/s.
    const stepUp = new LiveFeed();
    stepUp.add(dash(0), t0);
    stepUp.add(dash(100), t0 + 2_000);
    stepUp.add(dash(2_100), t0 + 4_000);
    const smallThenBig = stepUp.rate(t0 + 5_000) ?? 0;
    stepUp.add(dash(4_100), t0 + 6_000);
    const sustainedBig = stepUp.rate(t0 + 7_000) ?? 0;

    // 6) LIVE-RATE-3: a large 2,000-token reply followed 2s later by a small 100-token tick must NOT truncate the
    //    2,000-token burst early; it stays overlaid (~382 tok/s) for its full 5.5s hold, then drops cleanly.
    const stepDown = new LiveFeed();
    stepDown.add(dash(0), t0);
    stepDown.add(dash(100), t0 + 2_000);
    stepDown.add(dash(2_100), t0 + 4_000);
    stepDown.add(dash(2_200), t0 + 6_000);
    const bigThenSmallAt7s = stepDown.rate(t0 + 7_000) ?? 0;
    const bigThenSmallAt8_5s = stepDown.rate(t0 + 8_500) ?? 0;
    const bigThenSmallAt10s = stepDown.rate(t0 + 10_000) ?? 0;
    const bigThenSmallAt12s = stepDown.rate(t0 + 12_000) ?? 0;

    return {
      burstPeak, at12s, at15s, at16s, fastRate, fastMid, slowAt11s, slowAt17s,
      smallThenBig, sustainedBig, bigThenSmallAt7s, bigThenSmallAt8_5s, bigThenSmallAt10s, bigThenSmallAt12s,
    };
  });
  expect(res.burstPeak).toBeGreaterThan(200);
  expect(res.burstPeak).toBeLessThan(500);
  expect(res.at12s).toBeCloseTo(200, 0);
  expect(res.at15s).toBeCloseTo(200, 0);
  expect(res.at16s).toBe(0);
  expect(res.fastRate).toBeCloseTo(300, 0);
  expect(res.fastMid).toBeCloseTo(300, 0);
  expect(res.slowAt11s).toBeGreaterThan(80);
  expect(res.slowAt17s).toBe(0);
  expect(res.smallThenBig).toBeGreaterThan(300);
  expect(res.smallThenBig).toBeLessThan(420);
  expect(res.sustainedBig).toBeGreaterThanOrEqual(1000);
  expect(res.sustainedBig).toBeLessThan(1025);
  expect(res.bigThenSmallAt7s).toBeGreaterThan(350);
  expect(res.bigThenSmallAt7s).toBeLessThan(420);
  expect(res.bigThenSmallAt8_5s).toBeGreaterThan(350);
  expect(res.bigThenSmallAt8_5s).toBeLessThan(410);
  expect(res.bigThenSmallAt10s).toBeGreaterThan(10);
  expect(res.bigThenSmallAt10s).toBeLessThan(30);
  expect(res.bigThenSmallAt12s).toBe(0);
});

test('R13-7 & R13-8: jitter/skipped beats stay exact with conserved area, and post-barrier batch flush never spikes', async ({ page }) => {
  await open(page);
  const res = await page.evaluate(async () => {
    const { LiveFeed } = await import('/src/lib/live.ts');
    const dash = (output: number) => ({
      date: '2026-12-06',
      rangeKey: 'today',
      rangeLabel: '今天',
      dates: ['10:00'],
      providers: [{
        id: 'claude', name: 'Claude', available: true, summaryIncluded: true,
        tokens: output * 10, output, cost: output * 0.0001, requests: 1, history: [output * 10],
      }],
    });
    const t0 = 1_760_000_000_000;

    // 1) R13-7: steady 200 tok/s with late 4.3s tick, then 3.2s + 0.9s ticks.
    const jitter = new LiveFeed();
    jitter.add(dash(0), t0);
    jitter.add(dash(400), t0 + 2_000);
    jitter.add(dash(800), t0 + 4_000);
    jitter.add(dash(1_660), t0 + 8_300); // 4.3s late tick
    const lateRate = jitter.rate(t0 + 8_500) ?? 0;
    jitter.add(dash(2_300), t0 + 11_500); // 3.2s
    const midRate = jitter.rate(t0 + 11_600) ?? 0;
    jitter.add(dash(2_480), t0 + 12_400); // 0.9s
    const shortRate = jitter.rate(t0 + 12_500) ?? 0;

    // 2) R13-7: 5s cadence with one skipped beat (10s gap) stays at 200 tok/s (not 384).
    const skip5 = new LiveFeed();
    skip5.intervalMs = 5_000;
    skip5.add(dash(0), t0);
    skip5.add(dash(1_000), t0 + 5_000);
    skip5.add(dash(2_000), t0 + 10_000);
    skip5.add(dash(4_000), t0 + 20_000);
    const skip5Rate = skip5.rate(t0 + 20_500) ?? 0;

    // 3) R13-7: random deltas 100..1000 every 2s -> curve area matches actual output (no 1.4x-1.5x inflation).
    const rnd = new LiveFeed();
    rnd.history = 300_000;
    const deltas = [200, 900, 150, 850, 300, 100, 950, 400, 120, 880, 250, 750, 180, 920, 310, 640, 140, 890, 260, 700];
    let acc = 0;
    rnd.add(dash(0), t0);
    for (let i = 0; i < deltas.length; i++) {
      acc += deltas[i];
      rnd.add(dash(acc), t0 + (i + 1) * 2_000);
    }
    const stepMs = 100;
    const grid: number[] = [];
    for (let t = 0; t <= (deltas.length + 6) * 2_000; t += stepMs) grid.push(t0 + t);
    const area = rnd.rateSeries(grid).reduce<number>((sum, v) => sum + ((v ?? 0) * stepMs) / 1000, 0);
    const areaRatio = area / acc;

    // 4) R13-8: 15,000-token batch 2s after a cut (background return) or stop must stay ~250 tok/s, never 7,500.
    const afterCut = new LiveFeed();
    afterCut.add(dash(1_000), t0);
    afterCut.add(dash(1_000), t0 + 10_000, true); // cut at t0+10s
    afterCut.add(dash(16_000), t0 + 12_000); // 15,000 tokens 2s after cut
    const cutRate = afterCut.rate(t0 + 12_500) ?? 0;

    const afterStop = new LiveFeed();
    afterStop.add(dash(0), t0);
    afterStop.add(dash(200), t0 + 2_000);
    afterStop.markStopped(t0 + 10_000, 'claude');
    afterStop.add(dash(15_200), t0 + 12_000); // 15,000 tokens 2s after stop
    const stopRate = afterStop.rate(t0 + 12_500) ?? 0;

    return { lateRate, midRate, shortRate, skip5Rate, areaRatio, cutRate, stopRate };
  });

  expect(res.lateRate).toBeCloseTo(200, 0);
  expect(res.midRate).toBeCloseTo(200, 0);
  expect(res.shortRate).toBeCloseTo(200, 0);
  expect(res.skip5Rate).toBeCloseTo(200, 0);
  expect(res.areaRatio).toBeGreaterThan(0.85);
  expect(res.areaRatio).toBeLessThan(1.12);
  expect(res.cutRate).toBeGreaterThanOrEqual(200);
  expect(res.cutRate).toBeLessThanOrEqual(300);
  expect(res.stopRate).toBeGreaterThanOrEqual(200);
  expect(res.stopRate).toBeLessThanOrEqual(300);
});

test('R22: slow history filters do not pair the selected source with another tool’s rows or archive count', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const read = backend.history;
    backend.history = async (query) => {
      if (query.source === 'claude') await new Promise<void>(res => {
        document.body.dataset.waiting = '1';
        window.addEventListener('release-history', () => res(), { once: true });
      });
      return read(query);
    };
  });
  await radio(page, '历史').click();
  const log = page.locator('.panel-history');
  await expect(log.locator('.row')).toHaveCount(5);
  await log.getByRole('button', { name: 'Claude', exact: true }).click();
  await expect(page.locator('body')).toHaveAttribute('data-waiting', '1');
  await expect(log.locator('.row')).toHaveCount(0, {timeout: 1500});
  await expect(log.locator('.meta')).not.toContainText('共 7 条');
  await page.evaluate(() => window.dispatchEvent(new Event('release-history')));
  await expect(log.locator('.row')).toHaveCount(1);
  await expect(log.locator('.meta')).toHaveText('共 1 条');
  await log.getByRole('button', { name: '全部来源', exact: true }).click();
  await expect(log.locator('.meta')).toContainText('已归档 1 条');
  await log.getByRole('button', { name: '近 30 天', exact: true }).click();
  await expect(log.locator('.meta')).toHaveText('共 6 条');
});
