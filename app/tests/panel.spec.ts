// The panel against the fixtures: what each page shows and how its controls answer, so a regression in the port shows
// up before anyone opens the app.
import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import { PHONE_KEY, servePhone } from './phone';

const errors: string[] = [];
test.beforeEach(({ page }) => {
  errors.length = 0;
  page.on('pageerror', (error) => errors.push(String(error)));
  page.on('console', (message) => {
    if (message.type() === 'error' || message.text().includes('[svelte] derived_inert')) errors.push(message.text());
  });
});
test.afterEach(() => expect(errors).toEqual([]));

async function open(page: Page, query = '') {
  await page.goto('/' + query);
  await expect(page.locator('.dashboard')).toBeVisible();
  // The panel asks for a fresh reading as it opens; let that settle first.
  await page.waitForTimeout(300);
}
const button = (page: Page, label: string) => page.getByRole('button', { name: label, exact: true });
/** After a reload: the homepage drawn and the panel grown to it (it opens 400 high and fits its page a frame later),
 *  still for two frames, so a click aimed low on the page lands where it was aimed (FLAKE-1). */
async function settled(page: Page) {
  await expect(page.locator('.dashboard')).toBeVisible();
  await expect.poll(() => page.locator('.window').evaluate(async (box) => {
    const first = box.getBoundingClientRect().height;
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
    return first > 400 && box.getBoundingClientRect().height === first;
  })).toBe(true);
}
/** The panel's own dropdown: opens under its button, then the option is clicked. */
async function choose(page: Page, label: RegExp, option: string) {
  await page.getByRole('button', { name: label }).click();
  await page.getByRole('option', { name: option, exact: true }).click();
}

test('the range last picked is the one kept, however quickly the picks follow each other', async ({ page }) => {
  await open(page);
  /** The range the core reads now, as the next snapshot will carry it. */
  const reading = () => page.evaluate(async () => { const { backend } = await import('/src/lib/backend.ts'); return (await backend.snapshot()).rangeOptions?.find((o) => o.checked)?.action?.[1]; });
  const picker = page.locator('.picker .current');
  // Back to the range on screen before the new one's figures arrive: still a change.
  await choose(page, /统计范围/, '近 7 天');
  await choose(page, /统计范围/, '今天');
  await expect(picker).toHaveText('今天');
  await page.waitForTimeout(600);
  await expect(picker).toHaveText('今天');
  expect(await reading()).toBe('today');
  // Away and back while the first is still on its way: the last pick wins.
  for (const gap of [0, 60, 150, 320]) {
    await choose(page, /统计范围/, '近 30 天');
    await page.waitForTimeout(gap);
    await choose(page, /统计范围/, '昨天');
    await page.waitForTimeout(gap);
    await choose(page, /统计范围/, '近 30 天');
    await expect(picker).toHaveText('近 30 天');
    await page.waitForTimeout(600);
    await expect(picker).toHaveText('近 30 天');
    expect(await reading()).toBe('30d');
    await choose(page, /统计范围/, '今天');
    await page.waitForTimeout(600);
  }
});

test('the homepage shows Summary, the trend, the heatmap, the cards and the rows', async ({ page }) => {
  await open(page);
  await expect(page.locator('.heading')).toContainText('Starmeter');
  await expect(page.locator('.figure-label').first()).toHaveText('已知 API 估算');
  await expect(page.locator('.legend')).toHaveCount(8);
  await expect(page.locator('.chart path')).not.toHaveCount(0);
  await expect(page.locator('.squares .cell')).toHaveCount(24);
  // The tools that used the most first (as the models and projects are): the costliest, then tokens, then Credits.
  await expect(page.locator('.card .name')).toHaveText(['Claude', 'ChatGPT', 'Magpie', 'Grok Build', 'Gemini', 'OpenCode', 'Qoder']);
  await expect(page.getByRole('button', { name: /^其余 \d+ 个/ })).toHaveCount(0);
  await expect(page.locator('.card-note').filter({ hasText: '次已由 Magpie 计入' })).toBeVisible();
  await expect(page.locator('.row .title')).toContainText(['ChatGPT 订阅', 'Claude 订阅', 'Grok Build 订阅']);
  // Usage rows carry their 3pt bar, coloured by level (Gemini 订阅's from Antigravity among them); a plan with more
  // than one limit has a bar per window, side by side, named under it: five hours on the left and the week on the
  // right, Gemini 订阅's two groups a line each, ended by their logos; the row's figure the week's (本周已用).
  // A plan with three limits draws all three on one line: ChatGPT's Codex Spark and Claude's Fable beside the week.
  await expect(page.locator('.gauge')).toHaveCount(12);
  const plan = (name: string) => page.locator('button.row', { hasText: name });
  const names = (name: string) => plan(name).locator('.gauge-name');
  await expect(plan('ChatGPT 订阅').locator('.value')).toHaveText('本周已用 38%');
  await expect(plan('Claude 订阅').locator('.value')).toHaveText('本周已用 76%');
  await expect(plan('Gemini 订阅').locator('.value')).toHaveText('本周已用 9%');
  await expect(names('ChatGPT 订阅')).toHaveText(['5 小时 12%', '本周 38%', 'Codex Spark 4%']);
  await expect(names('Claude 订阅')).toHaveText(['5 小时 22%', '本周 76%', 'Fable 41%']);
  await expect(names('Gemini 订阅')).toHaveText(['5 小时 24%', '本周 9%', '5 小时 6%', '本周 18%']);
  const marks = plan('Gemini 订阅').locator('.marks');
  expect(await marks.evaluateAll((all) => all.map((one) => [one.getAttribute('aria-label'), one.children.length]))).toEqual([['Gemini', 1], ['Claude 和 GPT', 2]]);
  await expect(plan('ChatGPT 订阅').locator('.marks')).toHaveCount(0);
  await expect(names('Grok Build 订阅')).toHaveCount(0);
  // Each bar its own share and colour: the week's orange at 76%, five hours' the accent.
  const claude = await plan('Claude 订阅').locator('.gauge').evaluateAll((bars) => bars.map((bar) => {
    const fill = bar.firstElementChild as HTMLElement;
    return { share: Math.round((fill.getBoundingClientRect().width / bar.getBoundingClientRect().width) * 100), colour: getComputedStyle(fill).backgroundColor };
  }));
  expect(claude.map((bar) => bar.share)).toEqual([22, 76, 41]);
  expect(claude[0].colour).not.toBe(claude[1].colour);
  // Side by side and the same width; every plan's five hours in one column and its week in another, Gemini 订阅's
  // second line too; each line's logos at the right end of its names, under the end of its week's bar.
  const box = (name: string, selector: string) => plan(name).locator(selector).evaluateAll((all) => all.map((one) => one.getBoundingClientRect().toJSON()));
  const columns = async (name: string) => (await box(name, '.gauge')).map((bar) => [Math.round(bar.left), Math.round(bar.right)]);
  const chatgpt = await columns('ChatGPT 订阅');
  // A third limit takes a third column of the line, none left alone on a second under half the row (the user: 订阅那里
  // 感觉没以前好看): three bars the same width, side by side, at one height.
  expect(chatgpt).toHaveLength(3);
  chatgpt.forEach((bar) => expect(Math.abs(bar[1] - bar[0] - (chatgpt[0][1] - chatgpt[0][0]))).toBeLessThanOrEqual(1));
  expect(chatgpt[0][1]).toBeLessThan(chatgpt[1][0]);
  expect(chatgpt[1][1]).toBeLessThan(chatgpt[2][0]);
  expect(new Set((await box('ChatGPT 订阅', '.gauge')).map((bar) => Math.round(bar.top))).size).toBe(1);
  expect(await columns('Claude 订阅')).toEqual(chatgpt);
  // Gemini 订阅's two lines, two to a line, over the same width.
  const geminiColumns = await columns('Gemini 订阅');
  expect(geminiColumns[0][0]).toBe(chatgpt[0][0]);
  expect(Math.abs(geminiColumns[1][1] - chatgpt[2][1])).toBeLessThanOrEqual(1);
  expect(geminiColumns.slice(2)).toEqual(geminiColumns.slice(0, 2));
  const gemini = await box('Gemini 订阅', '.gauge');
  expect(gemini[2].top).toBeGreaterThan(gemini[0].bottom + 10);
  const ends = await box('Gemini 订阅', '.marks');
  ends.forEach((end, line) => {
    expect(Math.abs(end.right - gemini[line * 2 + 1].right)).toBeLessThan(1);
    expect(end.top).toBeGreaterThan(gemini[line * 2 + 1].bottom);
    expect(end.bottom).toBeLessThan(line ? Infinity : gemini[2].top);
  });
});

test('a homepage row held for a moment drags to another place in its group, a click still opens it, ⌥↑ ⌥↓ move it too', async ({ page }) => {
  await open(page);
  const order = () => page.locator('[data-module]').evaluateAll((all) => all.map((one) => (one as HTMLElement).dataset.module));
  const row = (key: string) => page.locator(`[data-module="${key}"]`);
  const plans = ['chatgpt', 'claude-subscription', 'cursor-subscription', 'gemini-subscription', 'qoder-subscription'];
  const apis = ['chatgpt-api', 'claude-api', 'deepseek', 'kimi-api'];
  expect(await order()).toEqual([...plans, ...apis, 'komari', 'updates']);
  /** Holds a row (or not long enough), then takes it to `y` in steps and lets go. */
  const drag = async (key: string, y: number, hold = 450) => {
    await row(key).scrollIntoViewIfNeeded();
    const box = (await row(key).boundingBox())!;
    await page.mouse.move(box.x + 80, box.y + 10);
    await page.mouse.down();
    await page.waitForTimeout(hold);
    await page.mouse.move(box.x + 80, y, { steps: 12 });
    await page.mouse.up();
  };
  // Held, it lifts; dragged above ChatGPT 订阅 it takes the first place, the others make way, and the release opens nothing.
  const top = (await row('chatgpt').boundingBox())!;
  await row('qoder-subscription').scrollIntoViewIfNeeded();
  const qoder = (await row('qoder-subscription').boundingBox())!;
  await page.mouse.move(qoder.x + 80, qoder.y + 10);
  await page.mouse.down();
  await page.waitForTimeout(450);
  await expect(row('qoder-subscription')).toHaveClass(/lifted/);
  await page.mouse.move(qoder.x + 80, top.y + 4, { steps: 12 });
  await expect(row('chatgpt')).toHaveAttribute('style', /translateY\([1-9]/);
  await page.mouse.up();
  await expect.poll(order).toEqual(['qoder-subscription', 'chatgpt', 'claude-subscription', 'cursor-subscription', 'gemini-subscription', ...apis, 'komari', 'updates']);
  await expect(page.locator('.dashboard')).toBeVisible();
  // A row stays in its group: Kimi API dragged far up stops at the head of the APIs.
  await drag('kimi-api', top.y - 40);
  await expect.poll(order).toEqual(['qoder-subscription', 'chatgpt', 'claude-subscription', 'cursor-subscription', 'gemini-subscription',
    'kimi-api', 'chatgpt-api', 'claude-api', 'deepseek', 'komari', 'updates']);
  // Moved without the hold, it was a scroll or a click: nothing moves.
  await drag('deepseek', top.y, 60);
  await expect.poll(order).toEqual(['qoder-subscription', 'chatgpt', 'claude-subscription', 'cursor-subscription', 'gemini-subscription',
    'kimi-api', 'chatgpt-api', 'claude-api', 'deepseek', 'komari', 'updates']);
  // A plain click still opens the row's page.
  await row('claude-subscription').locator('button').click();
  await expect(page.getByRole('heading', { name: 'Claude 订阅' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  // ⌥↓ on the row in focus moves it one down, and it keeps the focus.
  await row('chatgpt').locator('button').focus();
  await page.keyboard.press('Alt+ArrowDown');
  await expect.poll(order).toEqual(['qoder-subscription', 'claude-subscription', 'chatgpt', 'cursor-subscription', 'gemini-subscription',
    'kimi-api', 'chatgpt-api', 'claude-api', 'deepseek', 'komari', 'updates']);
  await expect(row('chatgpt').locator('button')).toBeFocused();
  await page.keyboard.press('Alt+ArrowUp');
  await expect.poll(order).toEqual(['qoder-subscription', 'chatgpt', 'claude-subscription', 'cursor-subscription', 'gemini-subscription',
    'kimi-api', 'chatgpt-api', 'claude-api', 'deepseek', 'komari', 'updates']);
  // 通用 → 主页顺序 says it is custom now, and puts the default back.
  await button(page, '主页模块与设置').click();
  await page.getByText('通用', { exact: true }).click();
  await expect(page.locator('.detail-row', { hasText: '主页顺序' }).first()).toContainText('自定义');
  await page.getByRole('button', { name: /^主页顺序/ }).click();
  await expect(page.getByText('在主页按住一行，拖到想要的位置', { exact: false })).toBeVisible();
  await page.getByRole('button', { name: '恢复默认顺序' }).click();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  await expect.poll(order).toEqual([...plans, ...apis, 'komari', 'updates']);
});

test('恢复默认顺序 puts the default order back at once, before the next snapshot comes (ORDER-3)', async ({ page }) => {
  await open(page);
  const order = () => page.locator('[data-module]').evaluateAll((all) => all.map((one) => (one as HTMLElement).dataset.module));
  const defaults = await order();
  await page.locator('[data-module="chatgpt"] button').focus();
  await page.keyboard.press('Alt+ArrowDown');
  await expect.poll(order).not.toEqual(defaults);
  // From here no new snapshot arrives: only what the reset itself answers.
  await page.evaluate(async () => {
    const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/backend.ts'));
    const { backend } = await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/backend.ts');
    backend.snapshot = () => new Promise(() => {});
  });
  await button(page, '主页模块与设置').click();
  await page.getByText('通用', { exact: true }).click();
  await page.getByRole('button', { name: /^主页顺序/ }).click();
  await page.getByRole('button', { name: '恢复默认顺序' }).click();
  for (let back = 0; back < 3; back++) await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  await expect.poll(order).toEqual(defaults);
});

test('允许折叠 in 外观 stays as switched before the next snapshot comes, and switches back as asked', async ({ page }) => {
  await open(page);
  // From here no new snapshot arrives: only what the switch itself answers.
  await page.evaluate(async () => {
    const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/backend.ts'));
    const { backend } = await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/backend.ts');
    backend.snapshot = () => new Promise(() => {});
  });
  await button(page, '主页模块与设置').click();
  await page.getByText('外观', { exact: true }).click();
  const fold = page.getByRole('switch', { name: /^允许折叠/ });
  const before = await fold.getAttribute('aria-checked');
  const after = before === 'true' ? 'false' : 'true';
  await fold.click();
  await expect(fold).toHaveAttribute('aria-checked', after);
  await page.waitForTimeout(700);
  await expect(fold).toHaveAttribute('aria-checked', after);
  await fold.click();
  await expect(fold).toHaveAttribute('aria-checked', before ?? 'false');
  await page.waitForTimeout(700);
  await expect(fold).toHaveAttribute('aria-checked', before ?? 'false');
});

test('a press let go off its row before the hold ends never lifts it, and the next click opens the row (ORDER-1)', async ({ page }) => {
  await open(page);
  const row = page.locator('[data-module="chatgpt"]');
  for (let round = 0; round < 3; round++) {
    const box = (await row.boundingBox())!;
    // Pressed just inside its left edge, moved a little off it (less than a drag's start), let go out there.
    await page.mouse.move(box.x + 1, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x - 3, box.y + box.height / 2);
    await page.mouse.up();
    await page.waitForTimeout(500);
    await expect(page.locator('.slot.lifted')).toHaveCount(0);
    await expect(page.locator('.rows.dragging')).toHaveCount(0);
  }
  // The very next click opens it.
  await row.locator('button').click();
  await expect(page.getByRole('heading', { name: 'ChatGPT 订阅' })).toBeVisible();
});

test('a row dragged while the homepage scrolls drops where it is let go (ORDER-2)', async ({ page }) => {
  await page.setViewportSize({ width: 376, height: 600 });
  await open(page);
  const order = () => page.locator('[data-module]').evaluateAll((all) => all.map((one) => (one as HTMLElement).dataset.module));
  const row = (key: string) => page.locator(`[data-module="${key}"]`);
  const scroll = () => page.evaluate(() => document.querySelector('.home .viewport')!.scrollTop);
  await row('chatgpt').scrollIntoViewIfNeeded();
  const before = await scroll();
  const chatgpt = (await row('chatgpt').boundingBox())!;
  const gemini = (await row('gemini-subscription').boundingBox())!;
  await page.mouse.move(chatgpt.x + 80, chatgpt.y + 10);
  await page.mouse.down();
  await page.waitForTimeout(450);
  await expect(row('chatgpt')).toHaveClass(/lifted/);
  // The wheel scrolls the homepage 100 px under the held row; the row stays under the pointer.
  await page.mouse.wheel(0, 100);
  await expect.poll(scroll).toBeGreaterThan(before + 90);
  const scrolled = (await scroll()) - before;
  const held = (await row('chatgpt').boundingBox())!;
  expect(Math.abs(held.y - chatgpt.y)).toBeLessThan(2);
  // Taken past where Gemini 订阅's middle is on screen now, and let go: it lands after Gemini 订阅.
  // The pointer holds the row 10 px below its top: its middle is half its height less 10 below the pointer.
  const past = gemini.y - scrolled + gemini.height / 2 - (chatgpt.height / 2 - 10) + 12;
  await page.mouse.move(chatgpt.x + 80, past, { steps: 12 });
  await page.mouse.up();
  await expect.poll(order).toEqual(['claude-subscription', 'cursor-subscription', 'gemini-subscription', 'chatgpt', 'qoder-subscription',
    'chatgpt-api', 'claude-api', 'deepseek', 'kimi-api', 'komari', 'updates']);
  // Drawn again from the saved settings (into a page and back), the order is the same.
  await row('claude-subscription').locator('button').click();
  await expect(page.getByRole('heading', { name: 'Claude 订阅' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  expect((await order()).slice(0, 5)).toEqual(['claude-subscription', 'cursor-subscription', 'gemini-subscription', 'chatgpt', 'qoder-subscription']);
});

test('header buttons take clicks, and pinning turns the trend live', async ({ page }) => {
  await open(page);
  // No refresh or auto-detect in the header: opening reads what is due, pinning reads every few seconds, and
  // auto-detect lives in 通用.
  await expect(button(page, '刷新数据')).toHaveCount(0);
  await expect(button(page, '自动检测')).toHaveCount(0);
  await button(page, '钉住面板').click();
  await expect(page.getByLabel('实时用量图')).toBeVisible();
  await expect(button(page, '取消钉住面板')).toBeVisible();
  // Pinned, the grabber and the corner say it moves and resizes; no line of text spells it out.
  await expect(page.locator('.grabber')).toBeVisible();
  await expect(page.getByRole('separator', { name: '拖动调整大小' })).toBeVisible();
  await expect(page.getByText('拖动顶部移动面板')).toHaveCount(0);
  // Not in front, the shell says when the pointer comes in and goes out (not each move): in, they stay; out, they fade.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-hover', { detail: true })));
  await page.waitForTimeout(3000);
  await expect(page.locator('.grabber')).not.toHaveClass(/faded/);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-hover', { detail: false })));
  await expect(page.locator('.grabber')).toHaveClass(/faded/);
  // Pinned, the panel turns to 实时: what the AI is doing now.
  await expect(page.getByRole('radio', { name: '实时' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.panel-live')).toBeVisible();
  // 会话 picked while pinned stays, and fits down to the end of the third session; the rest is below, to scroll to or
  // to make the panel taller for.
  await page.getByRole('radio', { name: '会话' }).click();
  await expect(page.getByRole('radio', { name: '会话' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.session')).toHaveCount(5);
  const gap = async () => {
    const window = (await page.locator('.window').boundingBox())!, third = (await page.locator('.session').nth(2).boundingBox())!;
    return window.y + window.height - (third.y + third.height);
  };
  await expect.poll(gap).toBeLessThan(24);
  expect(await gap()).toBeGreaterThanOrEqual(0);
  // Opening a session, or turning to the cards, refits it (within the screen).
  const tall = async () => (await page.locator('.window').boundingBox())!.height;
  const compact = await tall();
  await page.locator('.session .head').first().click();
  await expect.poll(tall).toBeGreaterThan(compact + 40);
  await expect.poll(gap).toBeLessThan(24);
  await page.locator('.session .head').first().click();
  await expect.poll(tall).toBeLessThan(compact + 4);
  // The live tick reads again and the figures roll up.
  const before = await page.locator('.figure').nth(1).textContent();
  await expect.poll(async () => page.locator('.figure').nth(1).textContent(), { timeout: 8000 }).not.toBe(before);
  // Token / Token/s: the line becomes the last minute's output rate, and the choice is kept.
  await page.getByRole('radio', { name: 'Token/s' }).click();
  await expect(page.getByRole('radio', { name: 'Token/s' })).toHaveAttribute('aria-checked', 'true');
  expect(await page.evaluate(() => localStorage.getItem('starmeter.liveMode'))).toBe('rate');
  await page.getByRole('radio', { name: 'Token', exact: true }).click();
  await button(page, '取消钉住面板').click();
  await expect(page.getByLabel('实时用量图')).toHaveCount(0);
  await expect(page.locator('.grabber')).toHaveCount(0);
  // Unpinned, 会话 stays: picked while pinned, it is the user's.
  await expect(page.getByRole('radio', { name: '会话' })).toHaveAttribute('aria-checked', 'true');
});

test('a new range while pinned carries the live line on instead of starting it over', async ({ page }) => {
  await open(page);
  const result = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { LiveFeed } = await import('/src/lib/live.ts');
    const today = (await backend.snapshot()).dashboard!;
    const more = (d: typeof today, by: number, key = d.rangeKey) => ({ ...d, rangeKey: key,
      providers: d.providers.map((p) => ({ ...p, tokens: p.tokens * by, output: p.output * by })) });
    const feed = new LiveFeed(), t = Date.now();
    feed.add(today, t);
    feed.add(more(today, 1.01), t + 2000);
    const before = feed.samples.at(-1)!;
    // 近 7 天 totals far more: its reading carries on from the last one, and what it adds after keeps adding up.
    feed.add(more(today, 30, '7d'), t + 4000);
    feed.add(more(today, 30.2, '7d'), t + 6000);
    const samples = feed.samples;
    const near = (a: number, b: number) => Math.abs(a - b) <= 1e-6 * Math.max(1, Math.abs(b));
    return { count: samples.length, carried: near(samples[2].total, before.total) && near(samples[2].output, before.output),
      grew: samples[3].total > samples[2].total, rate: feed.rateAt(t + 6000) ?? 0,
      ranges: near(feed.value(samples[2]), LiveFeed.latest(more(today, 30, '7d'))) };
  });
  expect(result.count).toBe(4);
  expect(result.carried).toBe(true);
  expect(result.grew).toBe(true);
  expect(result.rate).toBeGreaterThan(0);
  // The line's height on the axis is the new range's newest point.
  expect(result.ranges).toBe(true);
});

test('pinned, the live chart draws a line for each tool, in Token and in Token/s', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  await button(page, '钉住面板').click();
  const canvas = page.locator('canvas.live');
  const read = () => canvas.evaluate((c) => ({ ...(c as HTMLElement).dataset }));
  // The fixtures add to several tools at each pinned reading: each gets its own line beside the total's.
  await expect.poll(async () => ((await read()).lines ?? '').split(',').filter(Boolean).length, { timeout: 20_000 }).toBeGreaterThan(1);
  await page.getByRole('radio', { name: 'Token/s' }).click();
  // Each tool's rate line (the Token lines above say nothing of them).
  await expect.poll(async () => Object.keys(JSON.parse((await read()).toolRates ?? '{}')).length, { timeout: 20_000 }).toBeGreaterThan(1);
  // The tools' rates make up the total's (once the top right has written its rate: after the pinning's zoom).
  await expect.poll(async () => (await read()).rate, { timeout: 10_000 }).toBeDefined();
  const seen = await read();
  const rates = Object.values(JSON.parse(seen.toolRates ?? '{}') as Record<string, number>);
  const sum = rates.reduce((a, b) => a + b, 0);
  expect(Math.abs(sum - Number(seen.rate))).toBeLessThanOrEqual(1 + rates.length * 0.1);
  await page.getByRole('radio', { name: 'Token', exact: true }).click();
});

test('pinned, tools far apart in size keep the live chart on a clean linear scale with all tool lines drawn', async ({ page }) => {
  test.setTimeout(60_000);
  // Claude adds 400 times what Magpie does at each reading: the chart stays linear (no log scale).
  await open(page, '?live-grow=claude:400000,codex:30000,magpie:1000');
  await button(page, '钉住面板').click();
  const canvas = page.locator('canvas.live');
  const read = () => canvas.evaluate((c) => ({ ...(c as HTMLElement).dataset }));
  await expect.poll(async () => { const lines = ((await read()).lines ?? '').split(','); return ['claude', 'codex', 'magpie'].every((id) => lines.includes(id)); }, { timeout: 20_000 }).toBe(true);
  expect((await read()).scale).toBe('linear');
  await page.getByRole('radio', { name: 'Token/s' }).click();
  await expect.poll(async () => Object.values(JSON.parse((await read()).toolRates ?? '{}') as Record<string, number>).filter((r) => r > 0).length, { timeout: 20_000 }).toBe(3);
  expect((await read()).scale).toBe('linear');
  await page.getByRole('radio', { name: 'Token', exact: true }).click();
});

test('pinned, every tool on the homepage has its line, one not used in the last minute barely there along the bottom with no dot', async ({ page }) => {
  test.setTimeout(60_000);
  // Only Claude adds anything; the homepage's other tools sit idle.
  await open(page, '?live-grow=claude:20000');
  await button(page, '钉住面板').click();
  const canvas = page.locator('canvas.live');
  const read = () => canvas.evaluate((c) => ({ ...(c as HTMLElement).dataset }));
  // In Token (Token/s is what a pinned panel shows first, as 网页版 does).
  await page.getByRole('radio', { name: 'Token', exact: true }).click();
  await expect.poll(async () => Number((await read()).added ?? 0), { timeout: 20_000 }).toBeGreaterThan(0);
  const lines = ((await read()).lines ?? '').split(',').filter(Boolean);
  expect(lines).toContain('claude');
  expect(lines.length).toBeGreaterThan(2);
  // Claude, adding all of it, is the total: its line and its dot would lie on the total's, so it draws neither (it read
  // as a dot trailing behind). The idle tools have no dot: dots only at the ends of lines that are moving. (Its line
  // eases up over a couple of seconds after a reading: waited for.)
  await expect.poll(async () => (await read()).under ?? '', { timeout: 10_000 }).toBe('claude');
  const ends = Object.values(JSON.parse((await read()).ends ?? '{}') as Record<string, [number, number]>);
  expect(ends.length).toBe(0);
  // In Token/s too: a line for each, the idle ones at zero.
  await page.getByRole('radio', { name: 'Token/s' }).click();
  await expect.poll(async () => Object.keys(JSON.parse((await read()).toolRates ?? '{}')).length, { timeout: 20_000 }).toBe(lines.length);
  // The rate eases in over 15 seconds (liveLines.ts): Claude's comes up from 0 in the moments after a reading lands, so
  // it is waited for, not read once (read just after a reading it was still 0.0 on a busy machine); the others stay 0.
  const writing = async () => Object.entries(JSON.parse((await read()).toolRates ?? '{}') as Record<string, number>).filter(([, r]) => r > 0).map(([id]) => id);
  await expect.poll(writing, { timeout: 20_000 }).toEqual(['claude']);
  await page.getByRole('radio', { name: 'Token', exact: true }).click();
});

test('pinned, tools of a like size keep the live chart on a straight scale', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  await button(page, '钉住面板').click();
  const canvas = page.locator('canvas.live');
  await expect.poll(async () => (await canvas.evaluate((c) => (c as HTMLElement).dataset.lines ?? '')).split(',').filter(Boolean).length, { timeout: 20_000 }).toBeGreaterThan(1);
  expect(await canvas.evaluate((c) => (c as HTMLElement).dataset.scale)).toBe('linear');
});

test('pinned, picking ranges back and forth adds nothing to the live line', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  await button(page, '钉住面板').click();
  await page.waitForTimeout(4500);
  const added = () => page.locator('.live').evaluate((c) => Number((c as HTMLElement).dataset.added ?? 0));
  // As a person picks: at the menu's own place, nothing scrolled to it first.
  const pick = async (label: string) => {
    const at = async (l: ReturnType<Page['locator']>) => { const b = (await l.boundingBox())!; await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2); };
    await at(page.locator('.picker .trigger'));
    await at(page.getByRole('option', { name: label, exact: true }));
  };
  for (const label of ['昨天', '今天', '近 7 天', '昨天', '今天']) {
    const before = await added();
    await pick(label);
    await page.waitForTimeout(700);
    // A new range, its sources arriving one by one, a gateway taking over its clients' requests: none of it is usage.
    expect(await added() - before, label).toBeLessThan(150_000);
    if (label === '昨天') {
      const settled = await added();
      await page.waitForTimeout(2500);
      expect(await added(), 'yesterday does not grow').toBe(settled);
    }
    expect(await page.evaluate(() => document.querySelector('.home .viewport')?.scrollTop ?? 0)).toBe(0);
  }
});

test('a request a gateway counts adds to the live line, however long its prompt and short its answer', async ({ page }) => {
  await open(page);
  const seen = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { LiveFeed } = await import('/src/lib/live.ts');
    const today = (await backend.snapshot()).dashboard!;
    // Logged by Magpie and by ChatGPT both: Magpie counts it, ChatGPT's counted part stays as it was.
    const later = { ...today, providers: today.providers.map((p) => (p.id === 'codex' || p.id === 'magpie' ? { ...p, tokens: p.tokens + 9000, output: p.output + 10 } : p)) };
    const feed = new LiveFeed(), t = Date.now();
    feed.add(today, t);
    feed.add(later, t + 2000);
    return { carried: today.providers.find((p) => p.id === 'codex')?.counted !== undefined, added: feed.samples.at(-1)!.total - feed.samples[0].total,
      rate: feed.rateAt(t + 2000) ?? 0 };
  });
  expect(seen.carried).toBe(true);
  expect(seen.added).toBe(9000);
  expect(seen.rate).toBeCloseTo(10 / 5.5, 5);
});

test('Token/s holds steady over the 5s step-hold window before dropping cleanly and formats integers below 1K', async ({ page }) => {
  await open(page);
  const rates = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { LiveFeed, rateText } = await import('/src/lib/live.ts');
    const today = (await backend.snapshot()).dashboard!;
    const out = (by: number) => ({ ...today, providers: today.providers.map((p) => (p.id === 'claude' ? { ...p, output: p.output + by, tokens: p.tokens + by * 50 } : p)) });
    const feed = new LiveFeed(), t = Date.now();
    feed.add(today, t);
    // Two seconds after pinning, a request that wrote 2,200 tokens is logged at once -> 2200 / 5.5s = 400 Token/s.
    feed.add(out(2200), t + 2000);
    // Holds steady across [2000, 7500) (5.5s hold at 2s cadence) and drops cleanly to 0 by +6s.
    return {
      series: [feed.rate(t + 2000) ?? 0, feed.rate(t + 4000) ?? 0, feed.rate(t + 7000) ?? 0, feed.rate(t + 8000) ?? 0],
      formatted: [rateText(0), rateText(0.4), rateText(0.6), rateText(3.4), rateText(9.8), rateText(999.6), rateText(1240)],
    };
  });
  expect(Math.round(rates.series[0])).toBe(400);
  expect(Math.round(rates.series[1])).toBe(400);
  expect(Math.round(rates.series[2])).toBe(400);
  expect(rates.series[3]).toBe(0);
  expect(rates.formatted).toEqual(['0', '0', '1', '3', '10', '1K', '1.2K']);
});

test('LiveFeed.markStopped drops rate to 0 within 2s while preserving earlier history', async ({ page }) => {
  await open(page);
  const result = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { LiveFeed } = await import('/src/lib/live.ts');
    const today = (await backend.snapshot()).dashboard!;
    const out = (by: number) => ({ ...today, providers: today.providers.map((p) => (p.id === 'claude' ? { ...p, output: p.output + by, tokens: p.tokens + by * 50 } : p)) });
    const feed = new LiveFeed(), t = Date.now();
    feed.add(today, t);
    feed.add(out(2200), t + 2000);
    // Session stops at t + 4000: historical peak at t + 2000 remains, rate glides to 0 immediately after stop.
    feed.markStopped(t + 4000, 'claude');
    feed.markStopped(t + 4000);
    const times = [t + 2000, t + 4000, t + 5000, t + 6000];
    return {
      raw: feed.rateSeries(times),
      smooth: feed.smoothRates(times),
      toolRaw: feed.rateSeries(times, 'claude'),
    };
  });
  expect(Math.round(result.raw[0] ?? 0)).toBe(400);
  expect(result.raw[1]).toBe(0);
  expect(result.toolRaw[1]).toBe(0);
  expect(result.smooth[3]).toBeLessThan(35);
});

test('会话 sits beside the groupings: running first, what each cost in the range, five shown and the rest behind 查看全部', async ({ page }) => {
  await open(page);
  // Its row leaves the other rows for the tab.
  await expect(page.locator('.row .title', { hasText: /^会话$/ })).toHaveCount(0);
  await page.getByRole('radio', { name: '会话' }).click();
  const cards = page.locator('.session');
  await expect(cards).toHaveCount(5);
  await expect(cards.first().locator('.title')).toHaveText('重做设置页的分段控件');
  // On the right, what the session cost in the range shown (today); this turn's tokens and cost under its state.
  await expect(cards.first().locator('.value')).toHaveText('$6.90');
  // Written as the tool cards write their figures: the theme's rounded digits, the $ smaller.
  const figure = cards.first().locator('.value .figure');
  expect(await figure.evaluate((e) => getComputedStyle(e).fontFamily)).toContain('ui-rounded');
  expect(await figure.locator('.sign').evaluate((e) => parseFloat(getComputedStyle(e).fontSize))).toBeLessThan(
    await figure.evaluate((e) => parseFloat(getComputedStyle(e).fontSize)),
  );
  await expect(cards.first()).toContainText('运行中 4 分钟');
  await expect(cards.first()).toContainText('本轮 2.41M Token · $0.92 · 9 次请求');
  await expect(page.locator('.session-list')).not.toContainText('等待输入');
  await expect(cards.nth(3)).toContainText('空闲 6 分钟');
  await expect(cards.nth(3)).toContainText('上一轮 640.2K Token · $0.12');
  // The rest are one click away, and then all there, to scroll to.
  await page.getByRole('button', { name: '查看全部 7 个会话' }).click();
  await expect(cards).toHaveCount(7);
  await expect(page.getByRole('button', { name: /查看全部/ })).toHaveCount(0);
  await expect(cards.last()).toContainText('空闲 3 小时');
  // Changed today, nothing spent: the figure is there, drawn quieter than one that has spent.
  await expect(cards.last().locator('.value')).toHaveText('$0.00');
  const weight = (card: typeof cards) => card.locator('.value .figure').evaluate((e) => Number(getComputedStyle(e).fontWeight));
  expect(await weight(cards.last())).toBeLessThan(await weight(cards.first()));
  // Two sessions of one name are told apart by when each began, and are still two: opening one opens only it.
  await expect(cards.nth(5).locator('.title')).toHaveText('修好 CI 的缓存 · 13:02');
  await expect(cards.nth(6).locator('.title')).toHaveText('修好 CI 的缓存 · 11-20 21:10');
  await cards.nth(6).locator('.head').click();
  await expect(cards.nth(6).locator('.turn')).toHaveCount(1);
  await expect(cards.nth(5).locator('.turn')).toHaveCount(0);
  // Opened, a card's turns are headed by what the whole session has cost.
  await expect(cards.nth(6).locator('.turn-heading')).toHaveText('harbor-api · 最近 1 轮 · 累计 $3.12');
  await cards.nth(6).locator('.head').click();
  // Under the list, which sessions are listed (those active in the range) and what the figures count.
  await expect(page.locator('.session-list .empty')).toHaveText('今天活动过的会话 · 金额只算今天');
  // A card opens its last turns.
  await cards.first().locator('.head').click();
  await expect(cards.first().locator('.turn')).toHaveCount(3);
  await expect(cards.first().locator('.turn-heading')).toHaveText('starmeter · 最近 3 轮 · 累计 $6.90');
  await expect(page.getByRole('switch', { name: /这一轮完成时提醒/ })).toBeVisible();
  // Not kept for the next opening: the panel opens on the homepage's 工具.
  await page.reload();
  await expect(page.getByRole('radio', { name: '工具' })).toHaveAttribute('aria-checked', 'true');
});

test('opened again, the panel is on the homepage with its cards by tool, wherever it was left; a tab picked holds while it is open', async ({ page }) => {
  await open(page);
  const tab = (name: string) => page.getByRole('radiogroup', { name: '卡片分组' }).getByRole('radio', { name, exact: true });
  /** Closed (a click elsewhere, Esc, the star) and opened again from the star. */
  const reopen = async () => {
    await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-closed')));
    await page.waitForTimeout(150);
    await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-opened', { detail: { modules: false, maxHeight: 900 } })));
  };
  const onTools = async (where: string) => {
    await expect(page.locator('.dashboard'), where).toBeVisible();
    await expect(page.locator('.page'), where).toHaveCount(0);
    await expect(tab('工具'), where).toHaveAttribute('aria-checked', 'true');
    await expect(page.locator('.list .card .name').first(), where).toHaveText('Claude');
  };
  // Left on 会话.
  await tab('会话').click();
  await expect(tab('会话')).toHaveAttribute('aria-checked', 'true');
  await reopen();
  await onTools('会话');
  // Left on 项目 (the computer's grouping, in its preferences): set back to 工具.
  await tab('项目').click();
  await expect(tab('项目')).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.list .card .name').first()).not.toHaveText('Claude');
  await reopen();
  await onTools('项目');
  // Left on a row's page, and in the settings.
  await page.locator('.row', { hasText: 'ChatGPT 订阅' }).click();
  await expect(page.locator('.page h2.title')).toHaveText('ChatGPT 订阅');
  await reopen();
  await onTools('a row\'s page');
  await button(page, '主页模块与设置').click();
  await expect(page.locator('.modules')).toBeVisible();
  await reopen();
  await expect(page.locator('.modules')).toHaveCount(0);
  await onTools('the settings');
  // Picked while it is open, a tab holds: 模型 stays 模型 for as long as the panel is open.
  await tab('模型').click();
  await page.waitForTimeout(2500);
  await expect(tab('模型')).toHaveAttribute('aria-checked', 'true');
});

test('a pinned panel resized at its edges lays its pages out at that width, and unpinning gives the size back', async ({ page }) => {
  await open(page);
  const resize = (width: number, height: number) =>
    page.evaluate(([w, h]) => window.dispatchEvent(new CustomEvent('panel-resized', { detail: { width: w, height: h } })), [width, height]);
  // Not pinned: the user can't have resized it, and the page keeps 360.
  await resize(480, 640);
  await expect(page.locator('.window')).toHaveCSS('width', '360px');
  await button(page, '钉住面板').click();
  await resize(480, 640);
  await expect(page.locator('.window')).toHaveCSS('width', '480px');
  await expect(page.locator('.window')).toHaveCSS('height', '640px');
  await expect(page.locator('.dashboard')).toHaveCSS('width', '464px');
  // The figures, the live chart and the cards reach the new right edge.
  const right = async (selector: string) => page.locator(selector).last().evaluate((e) => e.getBoundingClientRect().right);
  const edge = await right('.dashboard');
  expect(edge - (await right('.figure'))).toBeLessThan(16);
  expect(edge - (await right('.live'))).toBeLessThan(16);
  expect(edge - (await right('.panel-live .clock'))).toBeLessThan(16);
  // The corner handle follows the pointer: no wider than 480 (wider only adds air), no narrower than 360.
  const corner = async () => (await page.getByRole('separator', { name: '拖动调整大小' }).boundingBox())!;
  const drag = async (dx: number, dy: number) => {
    const c = await corner();
    await page.mouse.move(c.x + 15, c.y + 15);
    await page.mouse.down();
    await page.mouse.move(c.x + 15 + dx, c.y + 15 + dy, { steps: 6 });
    await page.mouse.up();
  };
  await drag(-60, -60);
  await expect(page.locator('.window')).toHaveCSS('width', '420px');
  await expect(page.locator('.window')).toHaveCSS('height', '580px');
  await drag(200, 0);
  await expect(page.locator('.window')).toHaveCSS('width', '480px');
  // Never shorter than the homepage's top down to its heatmap.
  await drag(0, -250);
  await expect.poll(async () => (await page.locator('.window').boundingBox())!.height).toBeLessThan(420);
  const floor = await page.locator('.heatmap').evaluate((e) => e.getBoundingClientRect().bottom);
  const panel = (await page.locator('.window').boundingBox())!;
  expect(panel.y + panel.height).toBeGreaterThanOrEqual(floor);
  await resize(480, 640);
  // A row's page takes the width too.
  await page.locator('.row').filter({ hasText: 'Claude 订阅' }).click();
  await expect(page.locator('.page .rule')).toHaveCSS('width', '448px');
  await page.keyboard.press('Escape');
  await button(page, '取消钉住面板').click();
  await expect(page.locator('.window')).toHaveCSS('width', '360px');
  await expect(page.locator('.dashboard')).toHaveCSS('width', '344px');
  await expect(page.locator('.card .cost').first()).toBeVisible();
});

test('a question under its row goes with its page: back is 取消, and nothing is left at the foot', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  await page.getByText('外观', { exact: true }).click();
  // Sample scrollTop & spinner across frames while opening an inline prompt: WebKit must not jump scrollTop on focus/select
  // or flash a brief spinner on the prompt row before the inline form opens.
  await page.evaluate(() => {
    const win = window as unknown as { __askScrollMax?: number; __askSpinnerSeen?: boolean };
    win.__askScrollMax = 0;
    win.__askSpinnerSeen = false;
    const sample = () => {
      const vp = document.querySelector('.rows .viewport') as HTMLElement | null;
      if (vp && vp.scrollTop > (win.__askScrollMax ?? 0)) win.__askScrollMax = vp.scrollTop;
      if (document.querySelector('.detail-row .spinner')) win.__askSpinnerSeen = true;
    };
    const obs = new MutationObserver(sample);
    obs.observe(document.body, { childList: true, subtree: true, attributes: true });
    let frames = 0;
    const tick = () => { sample(); if (++frames < 20) requestAnimationFrame(tick); else obs.disconnect(); };
    requestAnimationFrame(tick);
  });
  await page.getByText('汇率…').click();
  await expect(page.locator('.ask .field')).toBeFocused();
  await page.waitForTimeout(380);
  const flashCheck = await page.evaluate(() => {
    const win = window as unknown as { __askScrollMax?: number; __askSpinnerSeen?: boolean };
    return { maxScroll: win.__askScrollMax ?? 0, spinnerSeen: win.__askSpinnerSeen ?? false };
  });
  expect(flashCheck).toEqual({ maxScroll: 0, spinnerSeen: false });
  // Back by the button: the question is gone, from its row and from the foot.
  await button(page, '返回').click();
  await expect(page.locator('.modules')).toBeVisible();
  await expect(page.locator('.ask')).toHaveCount(0);
  await expect(page.locator('.ask-sheet')).toHaveCount(0);
  // And the action it belonged to is over: the same row asks again, afresh.
  await page.getByText('外观', { exact: true }).click();
  await page.getByText('汇率…').click();
  await expect(page.locator('.ask .field')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.ask')).toHaveCount(0);
  await expect(page.getByText('汇率…')).toBeVisible();
});

test('a click on ChatGPT 订阅 opens its page at once, also right after the panel opens (HOME-1)', async ({ page }) => {
  const heading = page.getByRole('heading', { level: 2, name: 'ChatGPT 订阅', exact: true });
  const row = page.locator('.home button.row').filter({ hasText: 'ChatGPT 订阅' });
  // The row's click as soon as the dashboard shows, the panel perhaps still 400pt tall and its first reading on the
  // way: the page opens and stays. Nothing about the panel's opening takes a chosen page back.
  await page.goto('/?mac');
  await expect(page.locator('.dashboard')).toBeVisible();
  await row.dispatchEvent('click');
  await expect(heading).toBeVisible();
  await page.waitForTimeout(1500);
  await expect(heading).toBeVisible();
  // A pointer's click, each time the panel opens afresh: one click on the row opens its page, without a retry. The
  // panel shows 400pt tall and grows to fit the homepage a frame later; the app's window is sized before it is shown,
  // so the click waits for that fit here, as a person's could only come after it.
  for (let time = 0; time < 5; time++) {
    await page.goto('/?mac');
    await expect(page.locator('.dashboard')).toBeVisible();
    await expect(page.locator('.window')).not.toHaveCSS('height', '400px');
    await row.click();
    await expect(heading).toBeVisible({ timeout: 1000 });
    await page.waitForTimeout(300);
    await expect(heading).toBeVisible();
  }
});

test('figures that come in while a row is pressed wait for its click, so the row stays under the pointer (HOME-1)', async ({ page }) => {
  await open(page);
  await expect(page.locator('.window')).not.toHaveCSS('height', '400px');
  const row = page.locator('.home button.row').filter({ hasText: 'ChatGPT 订阅' });
  const heading = page.getByRole('heading', { level: 2, name: 'ChatGPT 订阅', exact: true });
  const top = async () => (await row.boundingBox())!.y;
  const full = await top();
  // The homepage drawn short first (each tool's card with one model), as a reading still filling in draws it; the
  // next reading, the full one, is asked for and held back until let go.
  await page.evaluate(async () => {
    // The panel's own copy of the module (a dev server that has reloaded it serves it under a new address).
    const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/backend.ts'));
    const { backend } = await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/backend.ts');
    (window as unknown as { backend: typeof backend }).backend = backend;
    const real = backend.snapshot;
    const w = window as unknown as { short: boolean; gate: Promise<void> | null; letGo: () => void };
    w.short = true;
    w.gate = null;
    backend.snapshot = async () => {
      const answer = await real();
      if (w.short && answer.dashboard) for (const card of [...answer.dashboard.providers, ...(answer.dashboard.cards ?? [])]) card.models = card.models?.slice(0, 1);
      if (w.gate) await w.gate;
      return answer;
    };
    await backend.action(['set-group', 'tool']);
  });
  await expect.poll(top).toBeLessThan(full - 40);
  const short = await top();
  await page.evaluate(async () => {
    const w = window as unknown as { short: boolean; gate: Promise<void> | null; letGo: () => void };
    w.short = false;
    w.gate = new Promise((resolve) => (w.letGo = resolve));
    await (window as unknown as { backend: { action: (action: string[]) => Promise<unknown> } }).backend.action(['set-group', 'tool']);
  });
  // A person's click on the row: the full figures come in between the press and the release.
  const box = (await row.boundingBox())!;
  expect(box.y).toBe(short);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.evaluate(() => (window as unknown as { letGo: () => void }).letGo());
  await page.waitForTimeout(150);
  await page.mouse.up();
  await expect(heading).toBeVisible({ timeout: 1000 });
  // The click done, the figures it waited for are on the homepage.
  await page.keyboard.press('Escape');
  await expect.poll(top).toBe(full);
});

test('questions are answered in place, under the row that asked, not in a dialog', async ({ page }) => {
  await open(page);
  await page.locator('.row').filter({ hasText: 'ChatGPT 订阅' }).click();
  await page.getByText('订阅月费…').click();
  const field = page.locator('.ask .field');
  await expect(field).toBeFocused();
  await expect(field).toHaveValue('20.00');
  await field.fill('30');
  await page.keyboard.press('Enter');
  await expect(page.locator('.ask')).toHaveCount(0);
  await expect(page.getByRole('button', { name: /订阅月费/ })).toContainText('$30.00');
  // Esc cancels the question, not the page.
  await page.getByText('订阅月费…').click();
  await expect(field).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.ask')).toHaveCount(0);
  await expect(page.getByText('订阅月费…')).toBeVisible();
  // A wrong amount says so in place.
  await page.getByText('订阅月费…').click();
  await field.fill('abc');
  await page.keyboard.press('Enter');
  await expect(page.locator('.ask.notice')).toContainText('金额无效');
  await page.getByRole('button', { name: '好', exact: true }).click();
  // Deleting a Key confirms under its row, in red.
  await page.keyboard.press('Escape');
  await page.locator('.row').filter({ hasText: 'Claude API' }).click();
  await page.getByText('删除…').first().click();
  await expect(page.locator('.ask .title')).toHaveText('删除这把 Key？');
  await expect(page.locator('.ask .button.danger')).toHaveText('删除');
  await page.getByRole('button', { name: '取消', exact: true }).click();
  await expect(page.locator('.ask')).toHaveCount(0);
});

test('a header hint appears after the pointer rests', async ({ page }) => {
  await open(page);
  await button(page, '分享用量图').hover();
  await expect(page.getByRole('tooltip')).toHaveText('分享用量图');
  await page.mouse.move(10, 900);
  await expect(page.getByRole('tooltip')).toHaveCount(0);
});

test('pointing at a heatmap square reads it out on the line below', async ({ page }) => {
  await open(page);
  await expect(page.locator('.caption')).toHaveCount(0);
  const square = page.locator('.squares .cell').nth(10);
  await square.hover();
  await expect(page.locator('.caption')).toContainText('11月19日 Thu 10:00');
  await expect(page.locator('.caption')).toContainText('Token');
});

test('a new range brings its own dashboard', async ({ page }) => {
  await open(page);
  await choose(page, /统计范围/, '近 7 天');
  await expect(page.locator('.picker .current')).toHaveText('近 7 天');
  await expect(page.locator('.squares .cell')).toHaveCount(168);
  await expect(page.locator('.caption')).toContainText('连续');
  await expect(page.locator('.date').last()).toHaveText('11/19');
});

test('grouping by model or project swaps the cards, five of them and the rest behind 查看全部', async ({ page }) => {
  await open(page);
  await page.getByRole('radio', { name: '模型' }).click();
  await expect(page.getByRole('radio', { name: '模型' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.card .name').first()).toHaveText('Claude Opus 5.5');
  await expect(page.locator('.card .name')).toContainText(['Claude Sonnet 5.5']);
  await expect(page.locator('.card')).toHaveCount(5);
  await page.getByRole('button', { name: '查看全部 15 个模型' }).click();
  await expect(page.locator('.card')).toHaveCount(15);
  await expect(page.getByRole('button', { name: /查看全部/ })).toHaveCount(0);
  // Nothing folded into “其他”: every model has its card, and the list ends with 收起 under the last one (scrolled to
  // the end: higher up, 收起 stays at the bottom of what is in view).
  await expect(page.locator('.card .name', { hasText: '其他' })).toHaveCount(0);
  // Measured again until the panel has grown to its list and been scrolled to the end.
  const foldButton = page.locator('.cards').getByRole('button', { name: '收起', exact: true });
  await expect.poll(async () => {
    await page.locator('.viewport').evaluate((box) => { box.scrollTop = box.scrollHeight; });
    const [card, button, list] = await Promise.all([page.locator('.card').last().boundingBox(), foldButton.boundingBox(), page.locator('.dashboard').boundingBox()]);
    return Math.max(Math.abs(button!.y - (card!.y + card!.height)), Math.abs(list!.y + list!.height - (button!.y + button!.height + 6 + 4)));
  }).toBeLessThan(2);
  await page.getByRole('radio', { name: '项目' }).click();
  await expect(page.locator('.tabs .note')).toHaveCount(0);
  await expect(page.locator('.card')).toHaveCount(5);
  await expect(page.locator('.card .name').first()).toHaveText('starmeter');
  await page.getByRole('button', { name: '查看全部 6 个项目' }).click();
  await expect(page.locator('.card .name').last()).toHaveText('未标注项目');
  // Each grouping keeps what was opened in it: 模型 shown whole stays whole when it comes back.
  await page.getByRole('radio', { name: '模型' }).click();
  await expect(page.locator('.card')).toHaveCount(15);
});

/** The grouping's answers slowed (190 ms, as Codex measured them; 0 for their usual pace; 'held' until letGroups, so
 *  clicks made meanwhile all come before any answer however busy the machine: FLAKE-1), every action noted in
 *  window.asked. */
async function slowGroups(page: Page, slow: number | 'held' = 190) {
  await page.evaluate(async (slow) => {
    const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/backend.ts'));
    const { backend } = await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/backend.ts');
    const real = backend.action;
    const w = window as unknown as { asked: string[][]; letGroups: () => void; holdGroups: () => void };
    w.asked = [];
    let gate = Promise.resolve(), release = () => {};
    w.holdGroups = () => { gate = new Promise<void>((resolve) => (release = resolve)); };
    w.letGroups = () => release();
    if (slow === 'held') w.holdGroups();
    backend.action = async (action: string[]) => {
      w.asked.push(action);
      if (action[0] === 'set-group' && slow === 'held') await gate;
      else if (action[0] === 'set-group' && slow) await new Promise((resolve) => setTimeout(resolve, slow));
      return real(action);
    };
  }, slow);
}
/** The grouping's answers kept by slowGroups(page, 'held') let go; holdGroups keeps the next ones again. */
const letGroups = (page: Page) => page.evaluate(() => (window as unknown as { letGroups: () => void }).letGroups());
const holdGroups = (page: Page) => page.evaluate(() => (window as unknown as { holdGroups: () => void }).holdGroups());
/** Every frame for the time given: which grouping tab is lit, and the first card's name. */
const frames = (page: Page, ms: number) => page.evaluate(async (ms) => {
  const seen: { lit: string; card: string }[] = [];
  const until = performance.now() + ms;
  while (performance.now() < until) {
    seen.push({ lit: document.querySelector('.tabs [aria-checked="true"]')?.textContent ?? '',
      card: document.querySelector('.card .name')?.textContent?.trim() ?? '' });
    await new Promise(requestAnimationFrame);
  }
  return seen;
}, ms);

test('the grouping clicked last is the one kept, a click back to the one on screen among them (GROUP-PICK)', async ({ page }) => {
  await open(page);
  await slowGroups(page, 'held');
  await choose(page, /统计范围/, '近 7 天');
  // 模型, then back to 工具 before 模型's answer comes, while 近 7 天 is being read.
  await page.getByRole('radio', { name: '模型' }).click();
  await page.getByRole('radio', { name: '工具' }).click();
  await expect(page.getByRole('radio', { name: '工具' })).toHaveAttribute('aria-checked', 'true');
  await letGroups(page);
  await page.waitForTimeout(1200);
  await expect(page.getByRole('radio', { name: '工具' })).toHaveAttribute('aria-checked', 'true');
  // The cards are the tools', and the last grouping asked is 工具.
  await expect(page.getByRole('button', { name: 'Claude 详情' })).toBeVisible();
  const asked = await page.evaluate(() => (window as unknown as { asked: string[][] }).asked.filter((a) => a[0] === 'set-group').map((a) => a[1]));
  expect(asked.at(-1)).toBe('tool');
});

test('the grouping lit is the one clicked last, from the click on, and the cards before it are out of reach (GROUP-FLASH)', async ({ page }) => {
  await open(page, '?slow-ranges');
  await slowGroups(page, 'held');
  // Every frame from the click on 项目, the answers let go: which tab is lit.
  await page.getByRole('radio', { name: '模型' }).click();
  await page.getByRole('radio', { name: '项目' }).click();
  const lit = await page.evaluate(async () => {
    (window as unknown as { letGroups: () => void }).letGroups();
    const seen: string[] = [];
    const until = performance.now() + 1200;
    while (performance.now() < until) {
      seen.push(document.querySelector('.tabs [aria-checked="true"]')?.textContent ?? '');
      await new Promise(requestAnimationFrame);
    }
    return seen;
  });
  expect(new Set(lit)).toEqual(new Set(['项目']));
  await expect(page.locator('.card .name').first()).toHaveText('starmeter');
  // 近 7 天, 模型, then at once the first card: the tool card still on screen is held, its page doesn't open.
  await page.getByRole('radio', { name: '工具' }).click();
  await expect(page.getByRole('button', { name: 'Claude 详情' })).toBeVisible();
  // 近 7 天 read slowly (?slow-ranges): read through before the click, its taller heatmap moved the cards down under a
  // click aimed at the old place, which landed on 会话 instead (FLAKE-1).
  await choose(page, /统计范围/, '近 7 天');
  await page.getByRole('radio', { name: '模型' }).click();
  await expect(page.locator('.list')).toHaveAttribute('inert', '');
  await page.locator('.list .card').first().click({ force: true });
  await page.waitForTimeout(600);
  await expect(page.getByRole('heading', { name: 'Claude', exact: true })).toHaveCount(0);
  await expect(page.getByRole('radio', { name: '模型' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.card .name').first()).toHaveText('Claude Opus 5.5');
});

test('at their usual pace, a grouping picked while a range is read is kept to the end, the last click its own (GROUP-PICK)', async ({ page }) => {
  await open(page);
  await slowGroups(page, 0);
  // 模型 answers at once, while 近 7 天 is still read (the cards on screen still today's tools).
  await choose(page, /统计范围/, '近 7 天');
  await page.getByRole('radio', { name: '模型' }).click();
  const before = await frames(page, 120);
  expect(new Set(before.map((frame) => frame.lit))).toEqual(new Set(['模型']));
  await page.getByRole('radio', { name: '工具' }).click();
  const after = await frames(page, 1200);
  expect(new Set(after.map((frame) => frame.lit))).toEqual(new Set(['工具']));
  await expect(page.getByRole('button', { name: 'Claude 详情' })).toBeVisible();
  const asked = await page.evaluate(() => (window as unknown as { asked: string[][] }).asked.filter((a) => a[0] === 'set-group').map((a) => a[1]));
  expect(asked).toEqual(['model', 'tool']);
});

test('at their usual pace, the tool cards of a range still read are out of reach once 模型 is picked (GROUP-FLASH)', async ({ page }) => {
  // 近 7 天 read slowly, so the cards stay where they are under the click (FLAKE-1); 模型 answers at once.
  await open(page, '?slow-ranges');
  await slowGroups(page, 0);
  await choose(page, /统计范围/, '近 7 天');
  await page.getByRole('radio', { name: '模型' }).click();
  await page.waitForTimeout(60);
  await expect(page.locator('.list')).toHaveAttribute('inert', '');
  await page.locator('.list .card').first().click({ force: true });
  await page.waitForTimeout(800);
  await expect(page.getByRole('heading', { name: 'Claude', exact: true })).toHaveCount(0);
  await expect(page.getByRole('radio', { name: '模型' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.card .name').first()).toHaveText('Claude Opus 5.5');
  await expect(page.locator('.list')).not.toHaveAttribute('inert', '');
});

test('工具, 模型, 项目: the grouping between is never drawn, the tool cards held until the projects\' come (GROUP-FLASH)', async ({ page }) => {
  await open(page);
  await slowGroups(page, 'held');
  const tools = (await page.locator('.card .name').first().textContent())!.trim();
  await page.getByRole('radio', { name: '模型' }).click();
  await page.getByRole('radio', { name: '项目' }).click();
  await letGroups(page);
  const seen = await frames(page, 1200);
  // Every frame the tools' cards or the projects', never the models' between.
  expect([...new Set(seen.map((frame) => frame.card))].filter((card) => card !== tools && card !== 'starmeter')).toEqual([]);
  expect(seen.at(-1)!.card).toBe('starmeter');
  // 工具, 模型, back to 工具: the models' never drawn either.
  await page.getByRole('radio', { name: '工具' }).click();
  await expect(page.locator('.card .name').first()).toHaveText(tools);
  await holdGroups(page);
  await page.getByRole('radio', { name: '模型' }).click();
  await page.getByRole('radio', { name: '工具' }).click();
  await letGroups(page);
  const back = await frames(page, 1000);
  expect(new Set(back.map((frame) => frame.card))).toEqual(new Set([tools]));
});

test('工具, 模型, 工具 with the readings slow to come: the models\' cards are never drawn in between (R7-1)', async ({ page }) => {
  await open(page);
  // 工具 is clicked while 模型's action is on its way (held until both clicks are made); each reading of the whole
  // panel takes 250 ms, as the app's can over IPC. The reading asked once 模型's action is done (after 工具 was clicked,
  // so it counts) answers 模型's cards; 工具's action is then done before the reading after it comes, and its receipt
  // (carrying the preferences, as a module's or a theme's does) has the page look again at once.
  await page.evaluate(async () => {
    const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/backend.ts'));
    const { backend } = await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/backend.ts');
    const action = backend.action, snapshot = backend.snapshot, w = window as unknown as { letGroups: () => void };
    const gate = new Promise<void>((resolve) => (w.letGroups = resolve));
    backend.action = async (asked: string[]) => {
      if (asked[0] !== 'set-group') return action(asked);
      await gate;
      const receipt = await action(asked);
      return { ...receipt, preferences: (await snapshot()).preferences };
    };
    backend.snapshot = async () => { const shot = await snapshot(); await new Promise((resolve) => setTimeout(resolve, 250)); return shot; };
  });
  const tools = (await page.locator('.card .name').first().textContent())!.trim();
  await page.getByRole('radio', { name: '模型' }).click();
  await page.getByRole('radio', { name: '工具' }).click();
  await letGroups(page);
  const seen = await frames(page, 2000);
  expect(new Set(seen.map((frame) => frame.card))).toEqual(new Set([tools]));
  expect(new Set(seen.map((frame) => frame.lit))).toEqual(new Set(['工具']));
});

test('the grouping tabs move with the arrow keys, and Tab leaves them (GROUP-KEY)', async ({ page }) => {
  await open(page);
  const tool = page.getByRole('radio', { name: '工具' });
  const model = page.getByRole('radio', { name: '模型' });
  await tool.focus();
  await page.keyboard.press('ArrowRight');
  await expect(model).toHaveAttribute('aria-checked', 'true');
  await expect(model).toBeFocused();
  await expect(page.locator('.card .name').first()).toHaveText('Claude Opus 5.5');
  await page.keyboard.press('ArrowLeft');
  await expect(tool).toHaveAttribute('aria-checked', 'true');
  await expect(tool).toBeFocused();
  await expect(page.getByRole('button', { name: 'Claude 详情' })).toBeVisible();
  // One Tab stop for the group: the next Tab is past it.
  await expect(model).toHaveAttribute('tabindex', '-1');
  await page.keyboard.press('Tab');
  await expect(page.locator('.tabs [role="radio"]:focus')).toHaveCount(0);
});

/** ChatGPT 订阅 on its reserve: the week used up, what is left in Credits as its value, the single bar named under it. */
async function chatgptOnReserve(page: Page) {
  await page.evaluate(async () => {
    const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/backend.ts'));
    const { backend } = await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/backend.ts');
    const real = backend.snapshot;
    backend.snapshot = async () => {
      const shot = await real();
      const walk = (entries: { label?: string; module?: string; children?: unknown[] }[]) => {
        for (const entry of entries) {
          if (entry.module === 'chatgpt' && entry.label === 'ChatGPT 订阅') {
            Object.assign(entry, { value: '余 45,934 Credits', usageLevel: 'warning', share: 100, shareLevel: 'critical', detail: '本周已用 100%' });
            delete (entry as { gauges?: unknown }).gauges;
          }
          walk((entry.children ?? []) as typeof entries);
        }
      };
      walk(shot.entries);
      return shot;
    };
    // Something changed, as the engine says it: the panel reads the snapshot again.
    await backend.action(['set-group', 'tool']);
  });
}

test('a plan on its reserve names its single bar 本周已用, as its headline would', async ({ page }) => {
  await open(page);
  await chatgptOnReserve(page);
  const row = page.locator('.row', { hasText: 'ChatGPT 订阅' });
  await expect(row.locator('.value')).toHaveText('余 45,934 Credits');
  await expect(row.locator('.gauge-name')).toHaveText('本周已用 100%');
  await expect(row.locator('.gauge-label')).toHaveText('本周已用');
});

test('a range picked shows once read through, never the old range or a source at a time; the menu reads ahead', async ({ page }) => {
  const asked: string[] = [];
  page.on('console', (message) => { if (message.text().startsWith('[fixtures] action')) asked.push(message.text()); });
  await open(page);
  const tokens = page.locator('.summary .figure').nth(1);
  const today = (await tokens.textContent())!.trim();
  // Opening the range menu has its ranges read ahead.
  await page.getByRole('button', { name: /统计范围/ }).click();
  await expect.poll(() => asked.some((line) => line.includes('prefetch-ranges'))).toBe(true);
  // Watch every frame of the switch: what shows is today's figure, dimmed, until the week's is in whole.
  await page.evaluate(() => {
    const seen: { text: string; reading: boolean; magpie: string }[] = [];
    (window as unknown as { seen: typeof seen }).seen = seen;
    const look = () => {
      const figure = document.querySelectorAll('.summary .figure')[1]?.textContent?.trim() ?? '';
      const reading = document.querySelector('.dashboard')?.classList.contains('reading') ?? false;
      const magpie = [...document.querySelectorAll('.card')].find((card) => card.textContent?.includes('Magpie'))?.textContent ?? '';
      seen.push({ text: figure, reading, magpie });
      requestAnimationFrame(look);
    };
    look();
  });
  await page.getByRole('option', { name: '近 7 天' }).click();
  await expect(page.locator('.dashboard')).toHaveClass(/reading/);
  await expect(page.locator('.note', { hasText: '正在读取…' })).toBeVisible();
  await expect(page.locator('.dashboard')).not.toHaveClass(/reading/, { timeout: 5000 });
  await page.waitForTimeout(900);
  const week = (await tokens.textContent())!.trim();
  expect(week).not.toBe(today);
  const seen = await page.evaluate(() => (window as unknown as { seen: { text: string; reading: boolean; magpie: string }[] }).seen);
  // Before the week's figures: today's (dimmed while reading); after: the week's, rolled in, never one missing Magpie.
  for (const frame of seen) expect(frame.magpie).not.toContain('待同步');
  const first = seen.findIndex((frame) => frame.text !== today);
  expect(seen.slice(0, first).every((frame) => frame.text === today)).toBe(true);
  expect(seen.slice(first).every((frame) => !frame.reading)).toBe(true);
});

test('a newer version shows beside Starmeter, a pill until looked at and then a dot; 提醒 can keep the homepage quiet', async ({ page }) => {
  await open(page);
  const mark = page.locator('.heading .update-mark');
  // A ring with a down arrow in it, no words; on hover and to assistive technology, Starmeter's new version and the
  // tools' together. It opens 工具更新, Starmeter's own row first in it (用户选的方案 A), its page one level down.
  await expect(mark).toHaveClass(/fresh/);
  await expect(mark.locator('svg.ring circle')).toHaveCount(1);
  await expect(mark).toHaveText('');
  await expect(mark).toHaveAttribute('aria-label', 'Starmeter 有新版本 6.0.9 · 3 个工具可更新');
  await mark.click();
  await expect(page.locator('.dashboard')).toHaveCount(0);
  const first = page.locator('.detail-row').first();
  await expect(first).toContainText('Starmeter · 有新版本');
  await expect(first).toContainText('6.0.8 → 6.0.9');
  await first.click();
  await expect(page.getByText('更新到 6.0.9…')).toBeVisible();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  // Looked at: a dot, also after the panel is opened again; nothing moves or blinks.
  await expect(mark).not.toHaveClass(/fresh/);
  await expect(mark.locator('.dot')).toHaveCount(1);
  await page.reload();
  await settled(page);
  await expect(page.locator('.heading .update-mark')).not.toHaveClass(/fresh/);
  // In 工具更新, each row with a newer version has its 更新 pill to click, the pills in one column at the right edge
  // whether the row opens an app (no ↗ beside the pill) or runs a command; a command is never broken between words.
  await page.locator('.row', { hasText: '工具更新' }).click();
  const pills = page.locator('.value.pill', { hasText: '更新' });
  await expect(pills).toHaveCount(4);
  const edges = await pills.evaluateAll((all) => all.map((pill) => Math.round(pill.getBoundingClientRect().right)));
  expect(new Set(edges).size).toBe(1);
  const claude = page.locator('.detail-row', { hasText: 'Claude · 有新版本' });
  await expect(claude.locator('svg.out')).toHaveCount(0);
  const run = await page.locator('.detail-row', { hasText: 'Codex · 有新版本' }).locator('.detail').textContent();
  expect(run).toContain('brew\u00a0upgrade\u00a0-\u2060-\u2060cask\u00a0codex');
  await page.keyboard.press('Escape');
  // 提醒 → 主页提示工具更新 off: no mark, the 工具更新 row not highlighted (the notifications are the engine's, untouched).
  await button(page, '主页模块与设置').click();
  await page.getByText('提醒', { exact: true }).click();
  const hints = page.getByRole('switch', { name: /主页提示工具更新/ });
  await expect(hints).toHaveAttribute('aria-checked', 'true');
  await hints.click();
  await expect(hints).toHaveAttribute('aria-checked', 'false');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  await expect(page.locator('.heading .update-mark')).toHaveCount(0);
  await expect(page.locator('.row', { hasText: '工具更新' }).locator('.value.pill')).toHaveCount(0);
  await page.reload();
  await expect(page.locator('.dashboard')).toBeVisible();
  await expect(page.locator('.heading .update-mark')).toHaveCount(0);
});

test('what was opened stays open: 查看全部 and an opened session, across tabs, a page and a reload', async ({ page }) => {
  await open(page);
  await page.getByRole('radio', { name: '会话' }).click();
  await page.getByRole('button', { name: /查看全部 \d+ 个会话/ }).click();
  const sessions = await page.locator('.session').count();
  const head = page.locator('.session .head').first();
  await head.click();
  await expect(head).toHaveAttribute('aria-expanded', 'true');
  await page.getByRole('radio', { name: '项目' }).click();
  await page.getByRole('button', { name: /查看全部 \d+ 个项目/ }).click();
  const projects = await page.locator('.card').count();
  // Another tab and back, a page and back: nothing folded up.
  await page.getByRole('radio', { name: '会话' }).click();
  await expect(page.locator('.session')).toHaveCount(sessions);
  await expect(page.locator('.session .head').first()).toHaveAttribute('aria-expanded', 'true');
  await page.locator('.row', { hasText: 'Claude 订阅' }).click();
  await expect(page.locator('.dashboard')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  await expect(page.locator('.session')).toHaveCount(sessions);
  await expect(page.getByRole('button', { name: /查看全部/ })).toHaveCount(0);
  await expect(page.locator('.cards').getByRole('button', { name: '收起', exact: true })).toHaveAttribute('aria-expanded', 'true');
  // A reopened panel (the page loaded afresh) has them as they were.
  await page.reload();
  await settled(page);
  await page.getByRole('radio', { name: '项目' }).click();
  await expect(page.locator('.card')).toHaveCount(projects);
  await page.getByRole('radio', { name: '会话' }).click();
  await expect(page.locator('.session')).toHaveCount(sessions);
  await expect(page.locator('.session .head').first()).toHaveAttribute('aria-expanded', 'true');
  // Closed again, it stays closed.
  await page.locator('.session .head').first().click();
  await page.reload();
  await settled(page);
  await page.getByRole('radio', { name: '会话' }).click();
  await expect(page.locator('.session .head').first()).toHaveAttribute('aria-expanded', 'false');
});

test('a list opened with 查看全部 folds back with 收起 at its end, the button staying under the pointer', async ({ page }) => {
  // 用户：展开之后就是不能再折叠回去了. Sessions, models and projects alike; folded, it stays folded.
  await open(page);
  for (const [tab, item, more] of [['会话', '.session', /查看全部 \d+ 个会话/], ['模型', '.card', /查看全部 \d+ 个模型/], ['项目', '.card', /查看全部 \d+ 个项目/]] as const) {
    await page.getByRole('radio', { name: tab }).click();
    await expect(page.locator(item)).toHaveCount(5);
    await page.getByRole('button', { name: more }).click();
    const whole = await page.locator(item).count();
    expect(whole, tab).toBeGreaterThan(5);
    const fold = page.locator('.cards').getByRole('button', { name: '收起', exact: true });
    await expect(fold).toHaveAttribute('aria-expanded', 'true');
    await fold.click();
    await expect(page.locator(item), tab).toHaveCount(5);
    const again = page.getByRole('button', { name: more });
    await expect(again).toHaveAttribute('aria-expanded', 'false');
    // Still in sight, not off with the rows that went.
    await expect(again, tab).toBeInViewport();
  }
  await page.reload();
  await settled(page);
  await page.getByRole('radio', { name: '会话' }).click();
  await expect(page.locator('.session')).toHaveCount(5);
  await expect(page.getByRole('button', { name: /查看全部 \d+ 个会话/ })).toBeVisible();
});

test('a long list opened is drawn twenty at a time as its end comes near, its 收起 kept at the bottom all the while', async ({ page }) => {
  // 用户：查看全部和收起的时候都要用历史的方案，否则还要滑倒最下面才能收起……展开太多会卡顿，你会有逐步加载策略吗？
  await open(page);
  await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const snapshot = backend.snapshot;
    backend.snapshot = async () => {
      const shot = await snapshot();
      const cards = shot.dashboard?.cards;
      if (cards?.length) {
        shot.dashboard.cards = Array.from({ length: 80 }, (_, i) => ({ ...structuredClone(cards[i % cards.length]), id: `model-${i}`, name: `Model ${i}` }));
      }
      return shot;
    };
  });
  await page.getByRole('radio', { name: '模型' }).click();
  const cards = page.locator('.card');
  await expect(cards).toHaveCount(5);
  await page.getByRole('button', { name: '查看全部 80 个模型' }).click();
  // The first ones and twenty more, not all eighty at once.
  await expect(cards).toHaveCount(25);
  const viewport = page.locator('.viewport');
  const fold = page.locator('.cards').getByRole('button', { name: '收起', exact: true });
  // Halfway down the list, 收起 is at the bottom of what is in view, not off at the list's end.
  await viewport.evaluate((box) => { box.scrollTop = 600; });
  await expect.poll(async () => {
    const [button, view] = await Promise.all([fold.boundingBox(), viewport.boundingBox()]);
    return Math.round(view!.y + view!.height - (button!.y + button!.height));
  }).toBeGreaterThanOrEqual(8);
  await expect(fold).toBeInViewport();
  const lastInView = await cards.last().evaluate((card) => card.getBoundingClientRect().top < card.closest('.viewport')!.getBoundingClientRect().bottom);
  expect(lastInView).toBe(false);
  // The cards running on under it blur there.
  const row = page.locator('.cards .more-row');
  const band = () => row.evaluate((el) => getComputedStyle(el, '::before').opacity);
  await expect(row).toHaveClass(/floating/);
  await expect.poll(band).toBe('1');
  // Scrolled down, the rest come in batches until all eighty are there.
  await expect.poll(async () => {
    await viewport.evaluate((box) => { box.scrollTop = box.scrollHeight; });
    return cards.count();
  }, { timeout: 10_000 }).toBe(80);
  // Back in its place at the end, nothing blurs under it: what follows the list reads clearly
  // (用户：这收起都有问题, the note under the sessions blurred).
  await expect(row).not.toHaveClass(/floating/);
  await expect.poll(band).toBe('0');
  // Folded from where it stays, the button is still in view; opened again, it starts from the first batch.
  await viewport.evaluate((box) => { box.scrollTop = 600; });
  await fold.click();
  await expect(cards).toHaveCount(5);
  const again = page.getByRole('button', { name: '查看全部 80 个模型' });
  await expect(again).toBeInViewport();
  await again.click();
  await expect(cards).toHaveCount(25);
});

test('a service in trouble: the note on its card opens the status page, the card elsewhere its page', async ({ page }) => {
  // 用户：降级那个提醒是否可以直接看这个网页 (https://status.claude.com), not the page the card opens.
  await page.addInitScript(() => { (window as unknown as { opened: string[] }).opened = []; window.open = ((url: string) => { (window as unknown as { opened: string[] }).opened.push(url); return null; }) as typeof window.open; });
  await open(page, '?fixture=failed');
  const note = page.getByRole('button', { name: '打开 Claude 状态页' });
  await expect(note).toHaveText('服务部分降级 ↗');
  await note.click();
  expect(await page.evaluate(() => (window as unknown as { opened: string[] }).opened)).toEqual(['https://status.claude.com']);
  await expect(page.locator('.dashboard')).toBeVisible();
  // The card elsewhere opens its page, where the same trouble is a row saying what is wrong, opening the same page.
  await page.getByRole('button', { name: 'Claude 详情' }).click();
  const row = page.locator('.detail-row', { hasText: 'Claude 服务状态' });
  await expect(row).toContainText('服务部分降级');
  await expect(row).toContainText('Elevated errors on Claude Opus 5.5 · 正在调查');
  await row.click();
  expect(await page.evaluate(() => (window as unknown as { opened: string[] }).opened)).toEqual(['https://status.claude.com', 'https://status.claude.com']);
});

test('立即刷新 turns while its source is read again, and stops once it is in', async ({ page }) => {
  // The row is pressed for an action that redraws nothing by itself: it still shows it is working.
  await open(page);
  await page.locator('.row', { hasText: 'Grok Build 订阅' }).click();
  const again = page.locator('.detail-row', { hasText: '立即刷新' });
  await again.click();
  await expect(again.locator('.spinner')).toBeVisible();
  await expect(again.locator('.spinner')).toHaveCount(0, { timeout: 3000 });
  await expect(again.locator('.value')).toBeVisible();
});

test('a row opens its page, with usage bars and pace marks, and Esc comes back', async ({ page }) => {
  await open(page);
  await page.locator('.row', { hasText: 'Claude 订阅' }).click();
  await expect(page.locator('.page h2.title')).toHaveText('Claude 订阅');
  await expect(page.locator('.bar')).toHaveCount(3);
  await expect(page.locator('.pace')).toHaveCount(3);
  await expect(page.locator('.detail-row', { hasText: '打开订阅用量' }).locator('.out')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
});

test('a Key opens in place on its guide line', async ({ page }) => {
  await open(page);
  await page.locator('.row', { hasText: 'DeepSeek API' }).click();
  await expect(page.locator('.detail-row', { hasText: '重命名…' })).toHaveCount(0);
  const key = page.locator('.detail-row', { has: page.getByText('demo', { exact: true }) });
  await key.click();
  await expect(key).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.detail-row', { hasText: '删除…' })).toBeVisible();
  await expect(page.locator('.guide').first()).toBeVisible();
  await key.click();
  await expect(page.locator('.detail-row', { hasText: '删除…' })).toHaveCount(0);
});

test('UX20: module search takes me to the setting, keeps my place, and never checks a module for me', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  const grid = page.locator('.modules');
  const settings = grid.locator('.cell').evaluateAll((all) => all.slice(0, 4).map(c => c.getBoundingClientRect().top));
  expect(new Set(await settings).size).toBe(1);
  const field = grid.getByRole('searchbox');
  await expect(field).not.toBeFocused();
  const before = await grid.locator('.count').innerText();
  await page.keyboard.press('Control+f');
  await expect(field).toBeFocused();
  await field.fill('自动检测');
  await expect(grid.locator('.cell')).toHaveCount(1);
  await field.press('Enter');
  await expect(page.getByText('开始检测…', { exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(field).toHaveValue('自动检测');
  await field.fill('导出');
  await expect(grid.locator('.result')).toContainText('导出用量');
  await button(page, '数据 › 导出用量').click();
  await expect(page.getByText('JSON…', { exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await field.fill('Hub');
  await expect(grid.locator('.result')).toContainText('多设备');
  await field.press('Enter');
  await expect(page.getByRole('radio', { name: '多设备' })).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');
  await expect(field).toHaveValue('Hub');
  await field.fill('WebDAV');
  await field.press('Enter');
  await expect(page.getByText('配置 WebDAV 同步…', { exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await field.fill('任何网络');
  await field.press('Enter');
  await expect(page.getByRole('radio', { name: '任何网络' })).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');
  await field.fill('Summary');
  await field.press('Enter');
  await expect(grid.locator('.count')).toHaveText(before);
  await field.fill('  ClAuDe  ');
  await expect(grid.getByRole('button', { name: 'Claude', exact: true })).toBeVisible();
  await expect(grid.getByRole('button', { name: 'ChatGPT', exact: true })).toHaveCount(0);
  await field.fill('NoSuchModule999');
  await expect(grid.getByRole('status')).toBeVisible();
  await field.press('Escape');
  await expect(field).toHaveValue('');
  await expect(grid.locator('.count')).toHaveText(before);
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
});

for (const [lang, word] of [['en', 'Export'], ['zh-Hant', '匯率']]) {
  test(`UX20: settings names fit and search uses the displayed language in the standalone grid (${lang})`, async ({ page }) => {
    await page.addInitScript(code => localStorage.setItem('starmeter.language', code), lang);
    await page.goto('/?modules=1');
    const grid = page.locator('.modules');
    await expect(grid).toBeVisible();
    expect(await grid.locator('.line').first().locator('.name').evaluateAll(names =>
      names.filter(name => name.scrollWidth > name.clientWidth + 1).map(n => n.textContent))).toEqual([]);
    const field = grid.getByRole('searchbox');
    await expect(field).not.toBeFocused();
    await field.fill(word);
    await expect(grid.locator('.result').first()).toContainText(word);
    await grid.locator('.search button').click();
    await expect(field).toHaveValue('');
  });
}

test('UX-REDESIGN-1: under the figures, sessions running take me to 实时; plans to watch are left to their red rows', async ({ page }) => {
  await open(page);
  // Grok Build and Claude are orange or red under the cards, and stay the only place that says so.
  await expect(page.locator('.slot[data-module="cursor-subscription"]')).toBeAttached();
  const line = page.locator('.shortcuts .shortcut');
  await expect(line).toHaveText(['3 个会话在运行›']);
  await page.locator('.dashboard').evaluate((box) => box.closest('.viewport')!.scrollTop = 0);
  await line.click();
  await expect(page.getByRole('radio', { name: '实时' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByRole('radio', { name: '实时' })).toBeInViewport();
  // Pinned, the line is gone: 实时 is under the chart already.
  await button(page, '钉住面板').click();
  await expect(page.locator('.shortcuts')).toHaveCount(0);
});

test('UX-REDESIGN-1: the line says this computer\'s sessions among several, and is gone with none running', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('starmeter.language', 'en'));
  await open(page);
  const reread = async (running: boolean, devices: number) => {
    await page.evaluate(async ({ running, devices }) => {
      const { backend } = await import('/src/lib/backend.ts');
      const original = (backend as unknown as { original?: typeof backend.snapshot }).original ?? backend.snapshot;
      (backend as unknown as { original?: typeof backend.snapshot }).original = original;
      backend.snapshot = async () => {
        const shot = await original();
        if (!running) {
          for (const e of shot.entries) for (const c of e.children ?? []) if (c.statusLight === 'new') c.statusLight = undefined;
        }
        if (devices > 1 && shot.dashboard) shot.dashboard.deviceList = [
          { id: 'local', local: true, name: 'MacBook Pro', tokens: 41200000 },
          { id: 'studio', name: 'Mac Studio', tokens: 15300000 },
          { id: 'nas', name: 'NAS', tokens: 5460000 },
        ] as never;
        return shot;
      };
    }, { running, devices });
    await page.getByRole('radio', { name: 'Model', exact: true }).click();
    await page.getByRole('radio', { name: 'Tool', exact: true }).click();
  };
  const line = page.locator('.shortcuts .shortcut');
  await expect(line).toHaveText(['3 sessions running›']);
  await reread(true, 3);
  await expect(line).toHaveText(['3 sessions running here›']);
  const chart = page.locator('.dashboard .trend');
  const withLine = await chart.evaluate((el) => el.getBoundingClientRect().top);
  await reread(false, 3);
  await expect(page.locator('.shortcuts')).toHaveCount(0);
  // Without it the chart moves back up by the line's height.
  await expect.poll(() => chart.evaluate((el) => el.getBoundingClientRect().top)).toBeLessThan(withLine - 20);
});

test('a button the pointer was over is not left lit once the pointer leaves the panel or the panel closes', async ({ page }) => {
  await open(page);
  await settled(page);
  const chip = page.locator('.shortcuts .shortcut').first();
  const fill = () => chip.evaluate((el) => getComputedStyle(el).backgroundColor);
  // The fill eases between the two, so a reading is taken once it has stopped changing.
  const steady = async () => {
    let last = '';
    await expect.poll(async () => { const now = await fill(); const same = now === last; last = now; return same; }, { intervals: [120] }).toBe(true);
    return last;
  };
  const resting = await steady();
  await chip.hover();
  await expect.poll(fill).not.toBe(resting);
  const lit = await steady();
  // The host hears the pointer leave while another app is in front; the web view never does, so its hover stays.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-hover', { detail: false })));
  await expect.poll(fill).toBe(resting);
  // The next real move over the page brings the hover back where the pointer is.
  await page.mouse.move(...(await chip.boundingBox().then((b) => [b!.x + 12, b!.y + 8] as const)));
  await expect.poll(fill).toBe(lit);
  // Closed with the pointer on it: it opens again unlit.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-closed')));
  await expect.poll(fill).toBe(resting);
  await page.mouse.down();
  await page.mouse.up();
  await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains('pointer-away'))).toBe(false);
});

test('UX20: the four settings leave their names room in English, and a search keeps the panel as tall as the grid', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('starmeter.language', 'en'));
  await open(page);
  await button(page, 'Modules and settings').click();
  const grid = page.locator('.modules');
  await expect(grid.locator('.cell').first()).toBeVisible();
  // A setting has no checkbox: its name starts where the checkbox column was and has a margin to spare in any font.
  const spare = await grid.locator('.line').first().locator('.slot').evaluateAll((slots) => slots.map((slot) => {
    const name = slot.querySelector('.name')!, cell = slot.getBoundingClientRect();
    return { label: name.textContent, spare: cell.right - 14 - name.getBoundingClientRect().left - name.scrollWidth };
  }));
  expect(spare.map((s) => s.label)).toEqual(['Appearance', 'General', 'Alerts', 'Data']);
  for (const { label, spare: room } of spare) expect(room, label).toBeGreaterThanOrEqual(15);
  const height = () => page.locator('.window').evaluate((box) => Math.round(box.getBoundingClientRect().height));
  const still = async () => {
    let last = -1;
    await expect.poll(async () => { const now = await height(); const same = now === last; last = now; return same; }).toBe(true);
    return last;
  };
  const full = await still();
  const field = grid.getByRole('searchbox');
  for (const text of ['e', 'ex', 'exc', 'exch']) {
    await field.fill(text);
    await page.waitForTimeout(120);
    expect(await height(), text).toBeGreaterThanOrEqual(full - 1);
  }
  // Into the one result and back, the search kept: the grid comes back as tall as it was.
  await field.press('Enter');
  await expect(page.locator('.title', { hasText: 'Exchange rate…' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(field).toHaveValue('exch');
  expect(await still()).toBeGreaterThanOrEqual(full - 1);
  await field.fill('');
  expect(Math.abs(await still() - full)).toBeLessThanOrEqual(1);
});

test('settings: theme segments, switches and the module grid answer at once', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  await expect(page.locator('.modules .heading')).toHaveText('主页模块');
  // The settings are pages by what they are for, a group titled 设置 like the modules' below: 外观, 通用, 提醒, 数据
  // (网络访问 is the homepage's, beside 分享用量图); each cell an icon and a name, as tall as the others.
  await expect(page.locator('.modules .section').first()).toHaveText('设置');
  expect(await page.locator('.modules .cell').evaluateAll((cells) => cells.slice(0, 4).map((c) => c.getAttribute('aria-label'))))
    .toEqual(['外观', '通用', '提醒', '数据']);
  await expect(page.locator('.modules').getByRole('button', { name: '网络访问' })).toHaveCount(0);
  expect(new Set(await page.locator('.modules .cell').evaluateAll((cells) => cells.slice(0, 4).map((c) => c.getBoundingClientRect().height)))).toEqual(new Set([32]));
  await page.getByText('外观', { exact: true }).click();
  await page.getByRole('radio', { name: '深色' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await page.keyboard.press('Escape');
  await page.getByText('提醒', { exact: true }).click();
  const status = page.getByRole('switch', { name: /^服务状态/ });
  await expect(status).toHaveAttribute('aria-checked', 'false');
  await status.click();
  await expect(status).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');
  // Back on the grid: turning Claude off takes its card off the homepage.
  await page.getByRole('checkbox', { name: '在主页显示 Claude', exact: true }).click();
  await page.keyboard.press('Escape');
  await expect(page.locator('.card .name')).not.toContainText(['Claude']);
});

test('by night the solid panel lies on 网页版\'s sky, what floats on it in a blue of that sky; by day and in 手绘 as before', async ({ page }) => {
  await open(page);
  const look = () => page.locator('.window').evaluate((w) => {
    const css = getComputedStyle(w);
    return { colour: css.backgroundColor, image: css.backgroundImage, solid: css.getPropertyValue('--solid').trim() };
  });
  await button(page, '主页模块与设置').click();
  await button(page, '外观').click();
  await page.getByRole('radio', { name: '深色' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  // The phone's night: #1F3A7A at the top, #0E1D4C, #050A24 at the foot (the user: 电脑版的深色主页背景色弄成和手机版的一致).
  let seen = await look();
  expect(seen.image).toContain('rgb(31, 58, 122)');
  expect(seen.image).toContain('rgb(14, 29, 76)');
  expect(seen.image).toContain('rgb(5, 10, 36)');
  expect(seen.solid).toBe('#182D68');
  // The homepage too, and its range menu a blue of the sky, not the grey of before.
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  expect((await look()).image).toContain('rgb(31, 58, 122)');
  await page.locator('button[aria-haspopup=listbox]').first().click();
  await expect(page.locator('[role=listbox]')).toBeVisible();
  expect(await page.locator('[role=listbox]').evaluate((m) => getComputedStyle(m).backgroundColor)).toBe('rgb(24, 45, 104)');
  await page.keyboard.press('Escape');
  // 磨砂 and 玻璃 by night: the same sky laid over the material, thick and thin, and what floats in the same blue (用户：
  // 深色模式的磨砂和玻璃颜色需要对齐实色模式). The sky's colours as WebKit gives a mix: #1F3A7A is 0.121569 0.227451 0.478431.
  await button(page, '主页模块与设置').click();
  await button(page, '外观').click();
  for (const [name, material, veil] of [['磨砂', 'frosted', '0.8'], ['玻璃', 'glass', '0.56']]) {
    await page.getByRole('radio', { name }).click();
    await expect(page.locator('.window')).toHaveAttribute('data-material', material);
    seen = await look();
    expect(seen.image).toContain(`0.121569 0.227451 0.478431 / ${veil})`);
    expect(seen.image).toContain(`0.054902 0.113725 0.298039 / ${veil})`);
    expect(seen.image).toContain(`0.019608 0.039216 0.141176 / ${veil})`);
    expect(seen.solid).toBe('#182D68');
  }
  // By day: the white of before, no sky; 磨砂 the material alone.
  await page.getByRole('radio', { name: '浅色' }).click();
  expect((await look()).image).toBe('none');
  await page.getByRole('radio', { name: '实色' }).click();
  seen = await look();
  expect(seen.image).toBe('none');
  expect(seen.colour).toBe('rgb(253, 253, 253)');
  // 手绘 by night keeps its blackboard.
  await page.getByRole('radio', { name: '深色' }).click();
  await page.getByRole('radio', { name: '手绘' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-style', 'sketch');
  expect((await look()).image).not.toContain('rgb(31, 58, 122)');
});

test('全局快捷键 in 通用: off at first, a choice is kept, one already taken says so and keeps the old', async ({ page }) => {
  // 通用, with the row unfolded to its choices.
  const settings = async () => {
    await button(page, '主页模块与设置').click();
    await page.getByText('通用', { exact: true }).click();
    await page.getByRole('button', { name: /^全局快捷键/ }).click();
  };
  await open(page);
  await settings();
  const row = page.locator('.detail-row', { hasText: '全局快捷键' }).first();
  await expect(row).toContainText('不使用');
  await page.getByRole('radio', { name: '⌃⌥S', exact: true }).click();
  await expect(page.getByRole('radio', { name: '⌃⌥S', exact: true })).toHaveAttribute('aria-checked', 'true');
  expect(await page.evaluate(() => localStorage.getItem('starmeter.shortcut'))).toBe('ctrl-alt-s');
  // Held elsewhere: it says so where it was asked, and the choice stays as it was.
  await open(page, '?shortcut-taken');
  await settings();
  await expect(page.getByRole('radio', { name: '⌃⌥S', exact: true })).toHaveAttribute('aria-checked', 'true');
  await page.getByRole('radio', { name: '⌃⌥Space', exact: true }).click();
  await expect(page.getByText('快捷键已被占用')).toBeVisible();
  await expect(page.getByRole('radio', { name: '⌃⌥S', exact: true })).toHaveAttribute('aria-checked', 'true');
  expect(await page.evaluate(() => localStorage.getItem('starmeter.shortcut'))).toBe('ctrl-alt-s');
  // Taken by the time the panel loads again: the choice is kept, and the row says it does nothing for now.
  await expect(row).toContainText('当前被占用');
  // Off is always to be had.
  await page.getByRole('radio', { name: '不使用', exact: true }).click();
  await expect(row).not.toContainText('当前被占用');
  await expect(page.getByRole('radio', { name: '不使用', exact: true })).toHaveAttribute('aria-checked', 'true');
});

test('today\'s hour still under way is drawn at its pace, in the same line as the rest; yesterday\'s hours are whole', async ({ page }) => {
  // 用户：这个图对吗？最后怎么这么奇怪 (23 minutes' tokens on an axis of whole hours read as a fall); 不要虚线.
  await open(page);
  const pace = await page.evaluate(async () => {
    const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/chart.ts'));
    const chart = await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/chart.ts');
    const day = (chartPartial: number | null) => ({ dates: ['15:00', '15:23'], chartPartial }) as never;
    return { at23: chart.paceOf(day(23 * 60)), at2: chart.paceOf(day(120)), whole: chart.paceOf(day(null)), full: chart.paceOf(day(3600)),
      values: chart.paced([10, 20, 46], { dates: ['a', 'b', 'c'], chartPartial: 23 * 60 } as never) };
  });
  // 23 minutes in: scaled to the hour; two minutes in, counted as ten, so it doesn't leap; a whole hour as it is.
  expect(pace.at23).toBeCloseTo(3600 / 1380, 6);
  expect(pace.at2).toBe(6);
  expect([pace.whole, pace.full]).toEqual([1, 1]);
  expect(pace.values.slice(0, 2)).toEqual([10, 20]);
  expect(pace.values[2]).toBeCloseTo(46 * 3600 / 1380, 6);
  // No dashes anywhere: the fixtures' today ends 40 minutes into its hour, drawn in one solid line.
  const chart = page.locator('.summary svg.chart');
  await expect(chart.locator('path').first()).toBeVisible();
  await expect(chart.locator('path[stroke-dasharray]')).toHaveCount(0);
});

test('the card picture by night lies on the panel\'s night sky, lighter at the top than the foot; by day on white', async ({ page }) => {
  // 用户：分享图里，卡片深色和当前不一致 (it was a near black grey; the dark panel is the night sky now).
  await open(page);
  await button(page, '分享用量图').click();
  const ground = async () => {
    const src = await page.locator('.share-page .stage img').getAttribute('src');
    return page.evaluate(async (url) => {
      const image = new Image(); image.src = url!; await image.decode();
      const canvas = Object.assign(document.createElement('canvas'), { width: image.naturalWidth, height: image.naturalHeight });
      const ctx = canvas.getContext('2d')!; ctx.drawImage(image, 0, 0);
      // Down the middle of the left edge, clear of the figures: the ground and the tools' glows over it.
      const at = (f: number) => [...ctx.getImageData(6, Math.round(canvas.height * f), 1, 1).data.slice(0, 3)];
      return { top: at(0.12), middle: at(0.5), foot: at(0.9) };
    }, src);
  };
  await page.getByRole('radio', { name: '深色' }).click();
  await expect.poll(async () => (await ground()).top[2]).toBeGreaterThan(90);
  const night = await ground();
  for (const [r, g, b] of [night.top, night.middle]) expect(b).toBeGreaterThan(Math.max(r, g) + 25);
  expect(night.foot.reduce((a, c) => a + c)).toBeLessThan(night.top.reduce((a, c) => a + c));
  await page.getByRole('radio', { name: '浅色' }).click();
  await expect.poll(async () => Math.min(...(await ground()).middle)).toBeGreaterThan(200);
});

test('the header has the pin, settings, 网络访问 and share in a row, Starmeter whole beside them in every range, Chinese and English', async ({ page }) => {
  for (const english of [false, true]) {
    await open(page);
    if (english) {
      await page.evaluate(() => localStorage.setItem('starmeter.language', 'en'));
      await page.reload();
      await settled(page);
    }
    const names = english ? ['Pin the panel', 'Modules and settings', 'Network access', 'Share usage picture'] : ['钉住面板', '主页模块与设置', '网络访问', '分享用量图'];
    const slots = page.locator('.summary .buttons .slot');
    await expect(slots).toHaveCount(4);
    const labels = await slots.locator('button.hint-button').evaluateAll((buttons) => buttons.map((b) => b.getAttribute('aria-label')));
    expect(labels).toEqual(names);
    for (let i = 0; i < 8; i++) {
      await page.locator('.summary .picker button').click();
      await page.getByRole('option').nth(i).click();
      await expect(page.getByRole('option')).toHaveCount(0);
      const room = await page.evaluate(() => {
        const heading = document.querySelector('.summary .heading')!, words = document.createRange();
        words.selectNodeContents(heading);
        const boxes = [...document.querySelectorAll('.summary .buttons .slot, .summary .picker')].map((e) => e.getBoundingClientRect());
        return { spare: heading.getBoundingClientRect().width - words.getBoundingClientRect().width,
          apart: boxes.slice(1).every((box, j) => box.left >= boxes[j].right - 0.5), range: document.querySelector('.summary .picker')!.textContent!.trim() };
      });
      expect(room.spare, room.range).toBeGreaterThanOrEqual(0);
      expect(room.apart, room.range).toBe(true);
    }
  }
});

/** The green dot on the homepage's 网络访问 button while a way of it is on. */
const phoneDot = (page: Page) => page.locator('.summary .slot').filter({ has: button(page, '网络访问') }).locator('.phone-on');

for (const [lang, label, scope] of [['zh', '网络访问', '多设备'], ['zh-Hant', '網絡訪問', '多設備'], ['en', 'Network access', 'Multiple devices']]) {
  test(`网络访问: the scope selector fits beside the title in ${lang}`, async ({ page }) => {
    await page.addInitScript((language) => localStorage.setItem('starmeter.language', language), lang);
    await open(page);
    await button(page, label).click();
    const multi = page.getByRole('radio', { name: scope, exact: true });
    await multi.click();
    await expect(multi).toBeChecked();
    const header = page.locator('.network-head');
    const [title, scopes, box] = await Promise.all([header.locator('h2').boundingBox(), header.getByRole('radiogroup').boundingBox(), header.boundingBox()]);
    expect(Math.abs(title!.y + title!.height / 2 - scopes!.y - scopes!.height / 2), JSON.stringify({ title, scopes, box })).toBeLessThan(2);
    expect(title!.x + title!.width).toBeLessThan(scopes!.x);
    expect(scopes!.x + scopes!.width).toBeLessThanOrEqual(box!.x + box!.width);
  });
}

test('网络访问: a Hub form half filled stays as it was while 单设备 is looked at (UX-11)', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const action = backend.action;
    backend.action = async (args) => {
      if (args[0] !== 'configure-hub') return action(args);
      // As the engine asks: a form under the row, answered in the panel.
      await new Promise((resolve) => {
        const listener = (event: Event) => {
          if ((event as CustomEvent<{ id: number }>).detail.id !== 900) return;
          window.removeEventListener('panel-answer', listener);
          resolve(null);
        };
        window.addEventListener('panel-answer', listener);
        window.dispatchEvent(new CustomEvent('panel-ask', { detail: { id: 900, kind: 'form', title: '连接自建 Hub', detail: '', accept: '连接',
          fields: [{ key: 'url', label: 'Hub 地址', value: '', placeholder: '', hidden: false }, { key: 'token', label: '上报 Key', value: '', placeholder: '', hidden: true }] } }));
      });
      return { status: 'done' };
    };
  });
  await button(page, '网络访问').click();
  await page.getByRole('radio', { name: '多设备', exact: true }).click();
  const hub = page.getByRole('region', { name: 'Starmeter Hub' });
  await hub.getByText('连接自建 Hub…').click();
  const url = page.getByLabel('Hub 地址');
  await url.fill('https://hub.example');
  await page.getByRole('radio', { name: '单设备', exact: true }).click();
  await expect(url).toBeHidden();
  await page.getByRole('radio', { name: '多设备', exact: true }).click();
  await expect(url).toHaveValue('https://hub.example');
});

test('网络访问: combining computers is on 多设备 alone, the settings have no Hub of their own; the folder and WebDAV open in place there', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  await expect(page.getByText('外观', { exact: true })).toBeVisible();
  await expect(page.getByText('Hub', { exact: true })).toHaveCount(0);
  await button(page, '返回').click();
  await button(page, '网络访问').click();
  await page.getByRole('radio', { name: '多设备', exact: true }).click();
  const ways = page.getByRole('region', { name: '其他合并方式' });
  await expect(ways).toContainText('同步文件夹');
  await expect(ways).toContainText('WebDAV 同步');
  await ways.getByText('同步文件夹', { exact: true }).click();
  await expect(ways.getByText('选择同步文件夹…')).toBeVisible();
  await expect(page.getByRole('region', { name: 'Starmeter Hub' }).getByText('连接自建 Hub…')).toBeVisible();
});

test('Hub dashboard shortcut keeps a reverse proxy prefix and opens in admin mode as 多设备\'s link does', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const { backend, shell } = await import('/src/lib/backend.ts');
    const snapshot = backend.snapshot;
    backend.snapshot = async () => {
      const shot = await snapshot();
      const row = shot.moduleOptions?.find(entry => entry.label === 'Hub')?.children.find(entry => entry.label === '自建 Hub');
      row.children = [
        { label: '修改 Hub 连接…', action: ['configure-hub'], children: [] },
        { label: 'Hub 可更新', href: 'https://example.org/update', children: [] },
        { label: '以管理模式打开网页看板', href: 'https://hub.example/monitor/?ignored=1#admin=fixture', children: [] },
        { label: '断开自建 Hub', action: ['clear-hub'], children: [] },
      ];
      shot.dashboard.deviceList = [
        { id: 'local', local: true, name: 'MacBook Pro' },
        { id: 'remote', name: 'Dev workstation '.repeat(6) },
      ];
      shot.dashboard.deviceScope = 'remote';
      return shot;
    };
    shell.openLink = async (href) => { document.body.dataset.testLink = href; };
  });
  await page.getByRole('radio', { name: '模型' }).click();
  // A Hub connected, the name is Starmeter Hub and opens it (用户：如果配置了hub，那么starmeter品牌这里变成Starmeter Hub，可以点击进入hub).
  // With the upload key the engine put on 多设备's link, it opens in admin mode too (用户：从app的starmeter图标点进去的时候
  // 顺便帮忙把key填上，直接进入管理模式); the query is still left behind.
  const shortcut = button(page, '以管理模式打开 Hub 看板');
  await expect(shortcut).toBeVisible();
  await expect(shortcut).toContainText('Starmeter');
  await expect(shortcut.locator('.hub-word')).toHaveText('Hub');
  await shortcut.click();
  await expect(page.locator('body')).toHaveAttribute('data-test-link', 'https://hub.example/monitor/#admin=fixture');
  const picker = page.getByRole('button', { name: /^查看设备/ });
  // The computers' menu under the range's, their right edges one line: two choices of what the figures count.
  const [range, devices] = await Promise.all([page.locator('.picker').boundingBox(), picker.boundingBox()]);
  expect(Math.abs(range!.x + range!.width - (devices!.x + devices!.width))).toBeLessThanOrEqual(1);
  await picker.click();
  const menu = page.getByRole('listbox', { name: '查看设备' });
  await expect(menu.getByRole('option')).toHaveCount(3);
  expect(await menu.evaluate(el => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
  await page.keyboard.press('Escape');
  await button(page, '网络访问').click();
  await page.getByRole('radio', { name: '多设备', exact: true }).click();
  await page.getByText('以管理模式打开网页看板', { exact: true }).click();
  await expect(page.locator('body')).toHaveAttribute('data-test-link', 'https://hub.example/monitor/?ignored=1#admin=fixture');
});

test('网络访问: single-device sharing survives a visit to Hub and the Hub rows follow connection changes', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const { backend, shell } = await import('/src/lib/backend.ts');
    const snapshot = backend.snapshot, action = backend.action;
    let connected = false;
    backend.snapshot = async () => {
      const shot = await snapshot();
      const row = shot.moduleOptions?.find((e) => e.label === 'Hub')?.children.find((e) => e.label === '自建 Hub');
      if (connected && row) {
        row.value = '已连接';
        row.statusLight = 'ok';
        row.children = [
          { label: 'hub.example', verbatim: true, children: [] }, { label: '刚刚同步', children: [] },
          { label: '允许在 Hub 上实时查看', checked: true, action: ['set-hub-live', 'false'], children: [] },
          { label: '修改 Hub 连接…', action: ['configure-hub'], children: [] },
          { label: '打开网页看板', href: 'https://hub.example/', children: [] },
          { label: '断开自建 Hub', action: ['clear-hub'], children: [] },
        ];
      }
      return shot;
    };
    backend.action = async (args) => {
      if (['configure-hub', 'clear-hub'].includes(args[0])) {
        connected = args[0] === 'configure-hub';
        return { status: 'done' };
      }
      return action(args);
    };
    shell.openLink = async (href) => { document.body.dataset.testLink = href; };
  });
  await button(page, '网络访问').click();
  const single = page.getByRole('radio', { name: '单设备', exact: true });
  const multi = page.getByRole('radio', { name: '多设备', exact: true });
  await expect(single).toBeChecked();
  await expect(page.locator('.brand-link')).toHaveCount(0);
  await button(page, '开始').click();
  await expect(page.locator('.phone-page .address')).toBeVisible();
  await single.press('ArrowRight');
  await expect(multi).toBeChecked();
  await expect(page.getByRole('radio', { name: '同一网络 / 反代' })).toHaveCount(0);
  const hub = page.getByRole('region', { name: 'Starmeter Hub' });
  await expect(hub).toContainText('未连接');
  await hub.getByText('查看部署说明').click();
  await expect(page.locator('body')).toHaveAttribute('data-test-link', /docker\/hub$/);
  await hub.getByText('连接自建 Hub…').click();
  await expect(hub).toContainText('已连接');
  await expect(hub).toContainText('刚刚同步');
  // The switch is here, the settings have no page for the Hub any more.
  await expect(hub.getByText('允许在 Hub 上实时查看')).toBeVisible();
  await expect(hub.getByRole('button').first()).toContainText('打开网页看板');
  await hub.getByText('打开网页看板').click();
  await expect(page.locator('body')).toHaveAttribute('data-test-link', 'https://hub.example/');
  await button(page, '返回').click();
  await page.evaluate(() => { delete document.body.dataset.testLink; });
  await button(page, '打开 Hub 看板').click();
  await expect(page.locator('body')).toHaveAttribute('data-test-link', 'https://hub.example/');
  // One computer: no row for which computer, not a word saying it is this one.
  await expect(page.locator('.device-bar')).toHaveCount(0);
  await button(page, '网络访问').click();
  await multi.click();
  await hub.getByText('断开自建 Hub').click();
  await expect(hub).toContainText('未连接');
  await expect(page.locator('.brand-link')).toHaveCount(0);
  await multi.press('ArrowLeft');
  await expect(page.locator('.phone-page .address')).toBeVisible();
  await button(page, '停止').click();
});

test('网络访问: both ways off until their own 开始, a code for the same network, a public link through Cloudflare, and 停止 turns each off', async ({ page }) => {
  await open(page);
  // A button of its own on the homepage, beside 分享用量图; off, no dot on it.
  await expect(phoneDot(page)).toHaveCount(0);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  // Off as it opens (用户：默认，同一网络，任何网络都是停止状态，用户点击开始才开始): what 开始 gives, and no code.
  await expect(phone.getByRole('status')).toContainText('未开始');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(phone.locator('.on')).toHaveCount(0);
  await button(page, '开始').click();
  await expect(phone.locator('svg[role="img"]')).toBeVisible();
  // The address without its key, which stays in the code; on the same network no time limit, until 停止.
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  await expect(phone.locator('.note', { hasText: '只读' })).toContainText('一直开着');
  await expect(phone.locator('.note')).not.toContainText(['分钟']);
  // One short line under the code (用户：图中说明能省就省，简洁点，字太多), nothing of the sun here (it needs the https
  // link; the phone's page says so itself).
  await expect(phone.locator('.note')).toHaveText(['手机连同一个 Wi-Fi 后扫码。只读，点“停止”前一直开着。']);
  // Any network: off too, saying before its 开始 that the figures go through Cloudflare, and that it doesn't open in
  // parts of mainland China; nothing opened by looking.
  await page.getByRole('radio', { name: '任何网络' }).click();
  await expect(phone.getByRole('status')).toContainText('未开始');
  await expect(phone.locator('.note', { hasText: '数字会经过 Cloudflare' })).toBeVisible();
  await expect(phone.locator('.note', { hasText: '中国大陆部分地区打不开' })).toBeVisible();
  await expect(phone.locator('svg[role="img"]')).toHaveCount(0);
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
  // The public link has its hour.
  await expect(phone.locator('.note').first()).toContainText('还能用 59 分钟');
  // Its own 停止: the page stays 任何网络's, saying the link is closed, with 开始; the same network's code on all along.
  await button(page, '停止').click();
  await expect(page.getByRole('radio', { name: '任何网络' })).toHaveAttribute('aria-checked', 'true');
  await expect(phone.getByRole('status')).toContainText('外网链接已关闭');
  await expect(button(page, '开始')).toBeVisible();
  await page.getByRole('radio', { name: '同一网络 / 反代' }).click();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  // Left while on: back on the homepage, its button has a green dot; opened again, the code still there.
  await page.keyboard.press('Escape');
  await expect(page.locator('.phone-page')).toHaveCount(0);
  await expect(phoneDot(page)).toBeVisible();
  await button(page, '网络访问').click();
  // The code in the logo's look: dots, the three rounded eyes and the app icon in the middle.
  const code = phone.locator('svg.qr');
  await expect(code.locator('image')).toHaveCount(1);
  expect(await code.locator('circle').count()).toBeGreaterThan(100);
  // 停止 stays on the page: the code's place says it has stopped, and 开始 is the way on.
  await button(page, '停止').click();
  await expect(phone.getByRole('status')).toContainText('已停止');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(phone.locator('.address')).toHaveCount(0);
  await expect(phone.locator('.note')).toHaveText(['重新开始后，原来的二维码还能用。']);
  // The choices stay, still to pick between (用户：停止之后三个页面全没了).
  await expect(page.getByRole('radio', { name: '任何网络' })).toBeEnabled();
  await expect(button(page, '停止')).toHaveCount(0);
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  await expect(button(page, '停止')).toBeVisible();
  // Stopped and left: no dot.
  await button(page, '停止').click();
  await page.keyboard.press('Escape');
  await expect(phoneDot(page)).toHaveCount(0);
});

/** The panel's own copy of the backend module (a dev server that has reloaded it serves it under a new address), with
 *  its shell: a test swaps one of the shell's calls on it. */
const panelShell = `(async () => {
  const loaded = performance.getEntriesByType('resource').map((entry) => entry.name).filter((name) => name.includes('/src/lib/backend.ts'));
  return (await import(/* @vite-ignore */ loaded.at(-1) ?? '/src/lib/backend.ts')).shell;
})()`;

test('网络访问: nothing starts by opening the page or looking at a page, only by 开始; 停止 stays on its page; the app started again, each way as it was left', async ({ page }) => {
  // 用户：默认，同一网络，任何网络都是停止状态，用户点击开始才开始。……你要记住用户的状态。就算重新安装新版本，也要记住之前用户开没开。
  const counted = () => page.evaluate(async (source) => {
    const shell = await eval(source);
    const w = window as unknown as { starts: string[] };
    w.starts = [];
    for (const name of ['phoneStart', 'phonePublic']) {
      const real = shell[name];
      shell[name] = () => { w.starts.push(name); return real(); };
    }
  }, panelShell);
  const starts = () => page.evaluate(() => (window as unknown as { starts: string[] }).starts);
  await open(page, '?tailnet');
  await counted();
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await expect(phone.locator('.reach').getByRole('radio')).toHaveText(['同一网络 / 反代', '任何网络']);
  await expect(phone.getByRole('status')).toContainText('未开始');
  // Looking at 任何网络 and back starts nothing.
  await page.getByRole('radio', { name: '任何网络' }).click();
  await expect(phone.getByRole('status')).toContainText('未开始');
  await page.getByRole('radio', { name: '同一网络 / 反代' }).click();
  await expect(phone.getByRole('status')).toContainText('未开始');
  expect(await starts()).toEqual([]);
  // 开始: the same network's code; then 停止, on the page it was pressed on.
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  expect(await starts()).toEqual(['phoneStart']);
  await button(page, '停止').click();
  await expect(page.getByRole('radio', { name: '同一网络 / 反代' })).toHaveAttribute('aria-checked', 'true');
  await expect(phone.getByRole('status')).toContainText('已停止');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  // Left and opened again: still stopped, nothing started.
  await page.keyboard.press('Escape');
  await button(page, '网络访问').click();
  await expect(phone.getByRole('status')).toContainText('已停止');
  expect(await starts()).toEqual(['phoneStart']);
  // Stopped, then the app started again (the page loaded afresh, the server with it): still off.
  await page.reload();
  await settled(page);
  await counted();
  await expect(phoneDot(page)).toHaveCount(0);
  await button(page, '网络访问').click();
  await expect(phone.getByRole('status')).toContainText('未开始');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  // On (and the public link), then the app started again: both on again by themselves, the dot on the button, nothing
  // started by the page.
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  await page.getByRole('radio', { name: '任何网络' }).click();
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toContainText('trycloudflare.com');
  await page.reload();
  await settled(page);
  await counted();
  await expect(phoneDot(page)).toBeVisible();
  await button(page, '网络访问').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  await page.getByRole('radio', { name: '任何网络' }).click();
  await expect(phone.locator('.address')).toContainText('trycloudflare.com');
  expect(await starts()).toEqual([]);
  // Opened again after leaving it: as it was left.
  await page.keyboard.press('Escape');
  await button(page, '网络访问').click();
  await expect(phone.locator('svg.qr')).toBeVisible();
});

test('网络访问: a page\'s link is the same from one 开始 to the next and with the app started again; 换链接 asks once more, then the codes are new, each page its own', async ({ page }) => {
  // 用户：每次的内网链接都不同？那个key可不可以固定啊？用户可以手动刷新，刷新之前就不要改变，谢谢。
  await open(page, '?tailnet');
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  const near = page.getByRole('radio', { name: '同一网络 / 反代' }), anywhere = page.getByRole('radio', { name: '任何网络' });
  const link = () => phone.locator('.copy-link').first().getAttribute('title');
  const line = phone.locator('.link-line');
  // Off: nothing to change yet.
  await expect(line).toHaveCount(0);
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  const first = (await link())!;
  expect(first).toMatch(/^http:\/\/192\.168\.1\.20:51234\/#k=[0-9a-f]{32}/);
  // 停止 says the code stays good, and 开始 gives the same link.
  await button(page, '停止').click();
  await expect(phone.locator('.note')).toHaveText(['重新开始后，原来的二维码还能用。']);
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  expect(await link()).toBe(first);
  // The app started again (the page loaded afresh): the same link still.
  await page.reload();
  await settled(page);
  await button(page, '网络访问').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  expect(await link()).toBe(first);
  // 换链接 under the code, one quiet line; 停止 stays the page's one button, in the middle.
  await expect(line.getByRole('button')).toHaveText(['换链接']);
  await expect(phone.locator('.actions .action')).toHaveText(['停止']);
  // It asks first: 取消 leaves the link as it was.
  await line.getByRole('button', { name: '换链接' }).click();
  await expect(line).toContainText('原来的二维码将不能再用');
  await expect(line.getByRole('button')).toHaveText(['确定换', '取消']);
  expect(await link()).toBe(first);
  await line.getByRole('button', { name: '取消' }).click();
  await expect(line.getByRole('button')).toHaveText(['换链接']);
  expect(await link()).toBe(first);
  // Asked on this page, the question doesn't wait while another is looked at.
  await line.getByRole('button', { name: '换链接' }).click();
  await anywhere.click();
  await near.click();
  await expect(line.getByRole('button')).toHaveText(['换链接']);
  // 确定换: another key in the same address, at once, and the line says so for a moment.
  await line.getByRole('button', { name: '换链接' }).click();
  await line.getByRole('button', { name: '确定换' }).click();
  await expect(line).toHaveText('已换成新链接，手机重新扫码');
  const second = (await link())!;
  expect(second).not.toBe(first);
  expect(second.replace(/#k=[0-9a-f]+/, '')).toBe(first.replace(/#k=[0-9a-f]+/, ''));
  await expect(line.getByRole('button')).toHaveText(['换链接'], { timeout: 6000 });
  // The new one from then on, through a 停止.
  await button(page, '停止').click();
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  expect(await link()).toBe(second);
  // The VPN page's link is its own: untouched by that, and its 换链接 leaves the network's alone.
  await anywhere.click();
  await page.getByRole('radio', { name: 'Tailscale 等 VPN' }).click();
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  const vpn = (await link())!;
  expect(vpn).toContain('#k=9876543210abcdef9876543210abcdef');
  await line.getByRole('button', { name: '换链接' }).click();
  await line.getByRole('button', { name: '确定换' }).click();
  await expect(line).toHaveText('已换成新链接，手机重新扫码');
  expect(await link()).not.toBe(vpn);
  await near.click();
  expect(await link()).toBe(second);
  // In the panel's width the question stays on one line, in English too.
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
  await page.addInitScript(() => localStorage.setItem('starmeter.language', 'en'));
  await page.reload();
  await settled(page);
  await page.getByRole('button', { name: 'Network access', exact: true }).click();
  await page.getByRole('button', { name: 'Start', exact: true }).click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await line.getByRole('button', { name: 'New link' }).click();
  await expect(line.getByRole('button')).toHaveText(['Change it', 'Cancel']);
  const fit = await line.evaluate((element) => {
    const box = element.getBoundingClientRect(), panel = element.closest('.content')!.getBoundingClientRect();
    return { height: box.height, inside: box.left >= panel.left && box.right <= panel.right,
      level: new Set([...element.children].map((child) => Math.round(child.getBoundingClientRect().top + child.getBoundingClientRect().height / 2))).size };
  });
  expect(fit.inside).toBe(true);
  expect(fit.height).toBeLessThanOrEqual(38);
  expect(fit.level).toBe(1);
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
});

test('网络访问: under a code the whole link is written out, key and all: the address on a line, the key under it, inside the panel; side by side the key on two lines in each card; copied, nothing under it moves', async ({ page }) => {
  // 用户：二维码下方你直接显示长链接吧，这样用户就知道我们帮他拼了一个key一样的东西。否则现在没概念。
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: () => Promise.resolve() } });
  });
  await open(page, '?tailnet&wireguard');
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  const link = phone.locator('.copy-link');
  // What is written is the link itself, as the code carries it and a click copies it.
  await expect(link).toHaveText('http://192.168.1.20:51234/#k=0123456789abcdef0123456789abcdef&l=zh');
  expect(await link.getAttribute('title')).toBe('http://192.168.1.20:51234/#k=0123456789abcdef0123456789abcdef&l=zh');
  await expect(link.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  await expect(link.locator('.secret')).toHaveText('#k=0123456789abcdef0123456789abcdef&l=zh');
  const laid = () => page.evaluate(() => {
    const box = (element: Element) => { const b = element.getBoundingClientRect(); return { left: b.left, right: b.right, top: b.top, bottom: b.bottom, height: b.height }; };
    const content = box(document.querySelector('.phone-page .content')!);
    return [...document.querySelectorAll('.phone-page .copy-link')].map((element) => ({
      link: box(element), address: box(element.querySelector('.address')!), secret: box(element.querySelector('.secret')!),
      // Nothing of it cut: its box holds all it has to show.
      whole: element.scrollWidth <= element.clientWidth + 1 && element.scrollHeight <= element.clientHeight + 1,
      inside: box(element).left >= content.left && box(element).right <= content.right,
      card: element.closest('.card') ? box(element.closest('.card')!) : null,
    }));
  });
  const [single] = await laid();
  expect(single.whole && single.inside).toBe(true);
  // The address on one line, the key on the next, each a line tall.
  expect(single.secret.top).toBeGreaterThanOrEqual(single.address.bottom - 1);
  expect(single.address.height).toBeLessThan(20);
  expect(single.secret.height).toBeLessThan(20);
  // 换链接 right under it.
  const line = (await phone.locator('.link-line').boundingBox())!;
  expect(line.y).toBeGreaterThanOrEqual(single.link.bottom - 9);
  // Copied: 已复制链接 in the middle of the link's box, up and down and across (用户：已复制链接上下居中), the box as
  // large as it was, so nothing under it moves.
  await link.click();
  await expect(link.locator('.address')).toHaveText('已复制链接');
  await expect(link.locator('.secret')).toBeHidden();
  const copied = await laid();
  expect(copied[0].link.height).toBeCloseTo(single.link.height, 0);
  expect(copied[0].link.left).toBeCloseTo(single.link.left, 0);
  expect(copied[0].link.right).toBeCloseTo(single.link.right, 0);
  expect((await phone.locator('.link-line').boundingBox())!.y).toBeCloseTo(line.y, 0);
  const said = await link.locator('.address').evaluate((element) => {
    const range = document.createRange();
    range.selectNodeContents(element);
    const words = range.getBoundingClientRect(), box = element.closest('.copy-link')!.getBoundingClientRect();
    return { words: (words.top + words.bottom) / 2, box: (box.top + box.bottom) / 2, across: (words.left + words.right) / 2, middle: (box.left + box.right) / 2 };
  });
  expect(Math.abs(said.words - said.box)).toBeLessThanOrEqual(1);
  expect(Math.abs(said.across - said.middle)).toBeLessThanOrEqual(1);
  // Only 已复制链接 is read out, not the address kept unseen under it.
  await expect(link).toHaveAccessibleName('已复制链接');
  // Side by side (the VPN page's two codes): each card its own link, the key on two lines, both cards alike.
  await page.getByRole('radio', { name: '任何网络' }).click();
  await page.getByRole('radio', { name: 'Tailscale 等 VPN' }).click();
  await button(page, '开始').click();
  await expect(phone.locator('.card')).toHaveCount(2);
  await expect(link).toHaveText(['http://100.76.55.73:51234/#k=9876543210abcdef9876543210abcdef&l=zh', 'http://10.0.0.2:51234/#k=9876543210abcdef9876543210abcdef&l=zh']);
  const pair = await laid();
  for (const one of pair) {
    expect(one.whole).toBe(true);
    expect(one.link.left).toBeGreaterThanOrEqual(one.card!.left);
    expect(one.link.right).toBeLessThanOrEqual(one.card!.right);
    expect(one.address.height).toBeLessThan(20);
    // Two lines of key, broken in its middle.
    expect(one.secret.height).toBeGreaterThan(20);
    expect(one.secret.height).toBeLessThan(34);
  }
  expect(pair[0].card!.height).toBeCloseTo(pair[1].card!.height, 0);
  expect(pair[0].secret.top).toBeCloseTo(pair[1].secret.top, 0);
  // In 手绘 and 繁體 the link is longer (&l=zh-Hant&s=sketch): still whole, inside the panel.
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
  await page.addInitScript(() => { localStorage.setItem('starmeter.language', 'zh-Hant'); localStorage.setItem('starmeter.style', 'sketch'); });
  await page.reload();
  await settled(page);
  await page.getByRole('button', { name: '網絡訪問', exact: true }).click();
  await page.getByRole('button', { name: '開始', exact: true }).click();
  await expect(link).toHaveText(/^http:\/\/192\.168\.1\.20:51234\/#k=[0-9a-f]{32}&l=zh-Hant&s=sketch$/);
  const [long] = await laid();
  expect(long.whole && long.inside).toBe(true);
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
});

test('网络访问: each way stops on its own, the other\'s code staying as it was', async ({ page }) => {
  // 用户：为什么一按停止所有都停止了？同一网络和任何网络为什么是一切开始和结束？互不影响啊。
  const calls = () => page.evaluate(() => (window as unknown as { calls: string[] }).calls);
  await open(page, '?tailnet');
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const w = window as unknown as { calls: string[] };
    w.calls = [];
    for (const name of ['phoneStart', 'phoneStop', 'phonePublic', 'phonePrivate']) {
      const real = shell[name];
      shell[name] = () => { w.calls.push(name); return real(); };
    }
  }, panelShell);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  const local = page.getByRole('radio', { name: '同一网络 / 反代' }), anywhere = page.getByRole('radio', { name: '任何网络' });
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await anywhere.click();
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
  // Both on: a green dot after each.
  await expect(local.locator('.on')).toHaveCount(1);
  await expect(anywhere.locator('.on')).toHaveCount(1);
  // The same network's 停止: its page says so; the public link is still up, its code as it was.
  await local.click();
  await button(page, '停止').click();
  await expect(phone.getByRole('status')).toContainText('已停止');
  await expect(local.locator('.on')).toHaveCount(0);
  await expect(anywhere.locator('.on')).toHaveCount(1);
  await anywhere.click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
  expect(await calls()).toEqual(['phoneStart', 'phonePublic', 'phoneStop']);
  // The same network started again, the public link's code untouched; then the public link's 停止, the same network's
  // codes untouched.
  await local.click();
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await anywhere.click();
  await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
  await button(page, '停止').click();
  await expect(anywhere).toHaveAttribute('aria-checked', 'true');
  await expect(phone.getByRole('status')).toContainText('外网链接已关闭');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(anywhere.locator('.on')).toHaveCount(0);
  await expect(local.locator('.on')).toHaveCount(1);
  await local.click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  expect(await calls()).toEqual(['phoneStart', 'phonePublic', 'phoneStop', 'phoneStart', 'phonePrivate']);
  // 开始 again on 任何网络: a new link.
  await anywhere.click();
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
  // Left with only the public link on, the same network stopped: opened again, still stopped, the link still up.
  await local.click();
  await button(page, '停止').click();
  await page.keyboard.press('Escape');
  await expect(phoneDot(page)).toBeVisible();
  await button(page, '网络访问').click();
  await expect(phone.getByRole('status')).toContainText('已停止');
  await anywhere.click();
  await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
});

test('网络访问: the 停止 button sits symmetrically clear of the panel\'s bottom edge, centered at half width', async ({ page }) => {
  await open(page, '?tailnet');
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  const metrics = async () => {
    const stop = (await button(page, '停止').boundingBox())!, panel = (await page.locator('.window').boundingBox())!;
    const reach = (await phone.locator('.reach').boundingBox())!;
    return {
      bottom: panel.y + panel.height - (stop.y + stop.height),
      widthRatio: stop.width / reach.width,
      centerDiff: Math.abs((stop.x + stop.width / 2) - (panel.x + panel.width / 2)),
    };
  };
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await expect.poll(async () => (await metrics()).bottom).toBeGreaterThanOrEqual(15);
  await expect.poll(async () => (await metrics()).bottom).toBeLessThanOrEqual(18);
  expect((await metrics()).widthRatio).toBeCloseTo(0.5, 1);
  expect((await metrics()).centerDiff).toBeLessThanOrEqual(1.5);
  await page.getByRole('radio', { name: '任何网络' }).click();
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect.poll(async () => (await metrics()).bottom).toBeGreaterThanOrEqual(15);
  await expect.poll(async () => (await metrics()).bottom).toBeLessThanOrEqual(18);
});

test('网络访问: a public link still being made when 停止 is pressed leaves the next start alone (PHONE-3)', async ({ page }) => {
  await open(page);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  // The public link takes its time, and answers as the host does once the server it was for has stopped.
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const w = window as unknown as { letGo: () => void };
    shell.phonePublic = () => new Promise((_, refuse) => (w.letGo = () => refuse('手机查看已经关闭')));
  }, panelShell);
  await page.getByRole('radio', { name: '任何网络' }).click();
  await button(page, '开始').click();
  await expect(phone.locator('.wait')).toHaveText('正在向 Cloudflare 要链接…');
  await button(page, '停止').click();
  // Stopped at once, without the old request's wait; the same network's code a choice away.
  await expect(phone.getByRole('status')).toContainText('外网链接已关闭');
  await expect(phone.locator('.wait')).toHaveCount(0);
  await page.getByRole('radio', { name: '同一网络 / 反代' }).click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  // The old request answers late: nothing of it shows beside the new code.
  await page.evaluate(() => (window as unknown as { letGo: () => void }).letGo());
  await page.waitForTimeout(200);
  await expect(phone.locator('.failed')).toHaveCount(0);
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  // Nor on 任何网络's page: still stopped, as it was left.
  await page.getByRole('radio', { name: '任何网络' }).click();
  await expect(phone.getByRole('status')).toContainText('外网链接已关闭');
  await expect(phone.locator('.failed')).toHaveCount(0);
});

test('网络访问: 任何网络 chosen again while its link is made waits for that link, asking once (TUNNEL-1)', async ({ page }) => {
  await open(page);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const real = shell.phonePublic;
    const w = window as unknown as { asked: number; letGo: () => void };
    w.asked = 0;
    shell.phonePublic = () => {
      w.asked++;
      return new Promise((resolve) => (w.letGo = () => resolve(real())));
    };
  }, panelShell);
  const asked = () => page.evaluate(() => (window as unknown as { asked: number }).asked);
  await page.getByRole('radio', { name: '任何网络' }).click();
  await button(page, '开始').click();
  await expect(phone.locator('.wait')).toHaveText('正在向 Cloudflare 要链接…');
  // Back on 同一个网络 meanwhile: its code, its address and what to do with them, not the public link's wait.
  await page.getByRole('radio', { name: '同一网络 / 反代' }).click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect(phone.locator('.wait')).toHaveCount(0);
  await expect(phone.locator('.note').first()).toContainText('手机连同一个 Wi-Fi 后扫码。只读');
  // Back and forth while it is made: no second question, no second request; the wait stays.
  await page.getByRole('radio', { name: '任何网络' }).click();
  await page.waitForTimeout(200);
  await expect(button(page, '开始')).toHaveCount(0);
  await expect(phone.locator('.wait')).toHaveText('正在向 Cloudflare 要链接…');
  expect(await asked()).toBe(1);
  await page.evaluate(() => (window as unknown as { letGo: () => void }).letGo());
  await expect(phone.locator('.address')).toContainText('trycloudflare.com');
  expect(await asked()).toBe(1);
});

test('网络访问: a start that fails once says why and offers 重试, which starts it (PHONE-4)', async ({ page }) => {
  await open(page);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  // The next start fails once (its port taken for a moment), then works.
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const real = shell.phoneStart;
    let once = true;
    shell.phoneStart = () => (once ? ((once = false), Promise.reject('这台电脑暂时开不了端口，稍后再试')) : real());
  }, panelShell);
  await button(page, '停止').click();
  await button(page, '开始').click();
  await expect(phone.getByRole('status')).toContainText('没能开启');
  await expect(phone.locator('.failed')).toHaveText('这台电脑暂时开不了端口，稍后再试');
  await button(page, '重试').click();
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect(phone.locator('.failed')).toHaveCount(0);
  await expect(button(page, '停止')).toBeVisible();
});

test('网络访问: a public link that fails stays on 任何网络, says why in the code\'s place, with 重试 and 改用同一个网络', async ({ page }) => {
  await open(page);
  // Cloudflare not answering: twice (the first is asked again on its own), then the link as it comes.
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const real = shell.phonePublic;
    const w = window as unknown as { asked: number };
    w.asked = 0;
    shell.phonePublic = () => (++w.asked <= 2 ? Promise.reject('Cloudflare 这次没有连上，稍后再试') : real());
  }, panelShell);
  const asked = () => page.evaluate(() => (window as unknown as { asked: number }).asked);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await page.getByRole('radio', { name: '任何网络' }).click();
  await button(page, '开始').click();
  // 用户：在所有网络失败，应该停留在所有网络的页面，而不是返回到同一网络显示错误.
  await expect(phone.getByRole('status')).toContainText('没能生成外网链接');
  await expect(page.getByRole('radio', { name: '任何网络' })).toHaveAttribute('aria-checked', 'true');
  await expect(phone.locator('.failed')).toContainText('Cloudflare 这次没有连上');
  expect(await asked()).toBe(2);
  // No code, and nothing about the same network's: neither is what is chosen.
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(phone.locator('.address')).toHaveCount(0);
  await expect(phone.locator('.note', { hasText: '同一个网络（Wi-Fi）' })).toHaveCount(0);
  // 重试: the link this time, on 任何网络 still.
  await button(page, '重试').click();
  await expect(phone.locator('.address')).toContainText('trycloudflare.com');
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect(phone.locator('.failed')).toHaveCount(0);
  await expect(page.getByRole('radio', { name: '任何网络' })).toHaveAttribute('aria-checked', 'true');
});

test('网络访问: 改用同一个网络 from a failed public link shows the same network\'s code at once', async ({ page }) => {
  await open(page, '?tunnel-fails');
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  await page.getByRole('radio', { name: '任何网络' }).click();
  await button(page, '开始').click();
  await expect(phone.getByRole('status')).toContainText('没能生成外网链接');
  await button(page, '改用同一个网络').click();
  await expect(page.getByRole('radio', { name: '同一网络 / 反代' })).toHaveAttribute('aria-checked', 'true');
  await expect(phone.locator('svg.qr')).toBeVisible();
  await expect(phone.locator('.failed')).toHaveCount(0);
  // Trying again starts afresh: its 开始, without the last failure under it.
  await page.getByRole('radio', { name: '任何网络' }).click();
  await expect(phone.getByRole('status')).toContainText('未开始');
  await expect(button(page, '开始')).toBeVisible();
  await expect(phone.locator('.failed')).toHaveCount(0);
});

test('网络访问: a public link that drops stays on 任何网络, with 重新生成 in the code\'s place', async ({ page }) => {
  await open(page);
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const real = shell.phoneStatus;
    const w = window as unknown as { dropped: boolean };
    w.dropped = false;
    // Once dropped, the status says the server is up and its public link gone (its cloudflared ended).
    shell.phoneStatus = async () => {
      const view = await real();
      return w.dropped && view ? { ...view, public: null, secondsLeft: 0 } : view;
    };
  }, panelShell);
  await page.clock.install();
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await page.getByRole('radio', { name: '任何网络' }).click();
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toContainText('trycloudflare.com');
  await page.evaluate(() => { (window as unknown as { dropped: boolean }).dropped = true; });
  await page.clock.fastForward(10_500);
  await expect(phone.getByRole('status')).toContainText('外网链接断开了');
  await expect(page.getByRole('radio', { name: '任何网络' })).toHaveAttribute('aria-checked', 'true');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(button(page, '重新生成')).toBeVisible();
  await expect(button(page, '改用同一个网络')).toBeVisible();
});

test('网络访问: a public link that fails after 同一个网络 was chosen leaves that code alone (PHONE-12)', async ({ page }) => {
  for (const away of ['同一网络 / 反代']) {
    await open(page);
    await button(page, '网络访问').click();
    const phone = page.locator('.phone-page');
    await button(page, '开始').click();
    await expect(phone.locator('svg.qr')).toBeVisible();
    // The link takes its time (PHONE-11's wait), then fails for good.
    await page.evaluate(async (source) => {
      const shell = await eval(source);
      const w = window as unknown as { letGo: () => void };
      shell.phonePublic = () => new Promise((_, refuse) => (w.letGo = () => refuse('Cloudflare 这次没有给出链接，稍后再试')));
    }, panelShell);
    await page.getByRole('radio', { name: '任何网络' }).click();
    await button(page, '开始').click();
    await expect(phone.locator('.wait')).toHaveText('正在向 Cloudflare 要链接…');
    await page.getByRole('radio', { name: away }).click();
    const address = 'http://192.168.1.20:51234/';
    await expect(phone.locator('.address')).toHaveText(address);
    await page.evaluate(() => (window as unknown as { letGo: () => void }).letGo());
    await page.waitForTimeout(300);
    // The chosen code as it was, nothing of Cloudflare under it.
    await expect(page.getByRole('radio', { name: away })).toHaveAttribute('aria-checked', 'true');
    await expect(phone.locator('.address')).toHaveText(address);
    await expect(phone.locator('svg.qr')).toBeVisible();
    await expect(phone.locator('.failed')).toHaveCount(0);
    await expect(phone.locator('.stopped')).toHaveCount(0);
    // It is 任何网络's: said on its page, with 重试.
    await page.getByRole('radio', { name: '任何网络' }).click();
    await expect(phone.getByRole('status')).toContainText('没能生成外网链接');
    await expect(phone.locator('.failed')).toContainText('Cloudflare 这次没有给出链接');
    await expect(button(page, '重试')).toBeVisible();
  }
});

test('网络访问: the public link shows once a phone can open it, its wait saying so, and a wait run out says to give it a minute (PHONE-11)', async ({ page }) => {
  for (const query of ['', '?unchecked']) {
    await open(page, query);
    await button(page, '网络访问').click();
    const phone = page.locator('.phone-page');
    await button(page, '开始').click();
    await expect(phone.locator('svg.qr')).toBeVisible();
    // The host answers once the link is seen to open (or the wait for it is over): held here to look at the wait.
    await page.evaluate(async (source) => {
      const shell = await eval(source);
      const w = window as unknown as { letGo: () => void };
      const made = shell.phonePublic;
      shell.phonePublic = () => new Promise((done) => (w.letGo = () => done(made())));
    }, panelShell);
    await page.getByRole('radio', { name: '任何网络' }).click();
    await button(page, '开始').click();
    await expect(phone.locator('.wait')).toHaveText('正在向 Cloudflare 要链接…');
    await expect(phone.locator('.wait-detail')).toHaveText('确认手机能打开后再显示，通常十几秒');
    await expect(phone.locator('svg.qr')).toHaveCount(0);
    await page.evaluate(() => (window as unknown as { letGo: () => void }).letGo());
    await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
    await expect(phone.locator('svg.qr')).toBeVisible();
    await expect(phone.locator('.wait-detail')).toHaveCount(0);
    // Seen to open: nothing more said. Not seen in time: shown all the same, with what to do.
    await expect(phone.locator('.note.caution')).toHaveText(query ? ['还没确认手机能打开：扫码打不开就等一分钟再试'] : []);
    // The next round from both ways off, not as this one left them.
    await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
  }
});

test('网络访问: Tailscale and WireGuard are 任何网络\'s VPN page, beside Cloudflare\'s link, on and off by itself with a key of its own', async ({ page }) => {
  // 用户：同一网络|反代，任何网络，就这两个分类。tailscale,等vpn, cloudflare放到任意网络里. A phone on the tailnet or the
  // WireGuard network opens it from anywhere; the same network's page keeps the network's code only.
  await open(page, '?tailnet&wireguard');
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  const near = page.getByRole('radio', { name: '同一网络 / 反代' }), anywhere = page.getByRole('radio', { name: '任何网络' });
  const vpn = page.getByRole('radio', { name: 'Tailscale 等 VPN' });
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await expect(phone.locator('.card')).toHaveCount(0);
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:51234/');
  const localKey = (await phone.locator('.copy-link').getAttribute('title'))!.match(/#k=([0-9a-f]+)/)![1];
  // 任何网络: Cloudflare's link and the VPNs; looking at the VPN page starts nothing.
  await anywhere.click();
  await expect(phone.locator('.via').getByRole('radio')).toHaveText(['Cloudflare 临时链接', 'Tailscale 等 VPN']);
  await vpn.click();
  await expect(phone.getByRole('status')).toContainText('未开始');
  await expect(phone.getByRole('status')).toContainText('经 Tailscale 或 WireGuard 直连这台电脑');
  await expect(phone.getByText('在哪都能打开，不经过 Cloudflare')).toBeVisible();
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(phone.locator('.note.caution')).toHaveCount(0);
  // Its 开始: a code for each VPN, side by side, with a key of its own (not the same network's).
  await button(page, '开始').click();
  await expect(phone.locator('.card-title')).toHaveText(['Tailscale', 'WireGuard']);
  await expect(phone.locator('.card-detail')).toHaveText(['手机开着 Tailscale', '手机开着 WireGuard']);
  await expect(phone.getByRole('img', { name: '连着 Tailscale 的手机扫这个二维码' })).toBeVisible();
  await expect(phone.locator('.address')).toHaveText(['http://100.76.55.73:51234/', 'http://10.0.0.2:51234/']);
  const vpnKey = (await phone.locator('.copy-link').first().getAttribute('title'))!.match(/#k=([0-9a-f]+)/)![1];
  expect(vpnKey).not.toBe(localKey);
  await expect(async () => {
    const [left, right] = [(await phone.locator('.card').nth(0).boundingBox())!, (await phone.locator('.card').nth(1).boundingBox())!];
    expect(Math.abs(left.y - right.y)).toBeLessThan(1);
    expect(Math.abs(left.width - right.width)).toBeLessThan(1);
    expect(right.x).toBeGreaterThan(left.x + left.width);
  }).toPass();
  await expect(vpn.locator('.on')).toHaveCount(1);
  await expect(anywhere.locator('.on')).toHaveCount(1);
  await expect(near.locator('.on')).toHaveCount(1);
  // Each link copied on its own.
  await phone.locator('.address').nth(1).click();
  await expect(phone.locator('.address')).toHaveText(['http://100.76.55.73:51234/', '已复制链接']);
  // 同一个网络's 停止: the VPN codes as they were.
  await near.click();
  await button(page, '停止').click();
  await expect(near.locator('.on')).toHaveCount(0);
  await anywhere.click();
  await expect(phone.locator('.card')).toHaveCount(2);
  // The VPN page's 停止: said in the code's place; nothing on any more.
  await button(page, '停止').click();
  await expect(phone.getByRole('status')).toContainText('已停止');
  await expect(phone.getByRole('status')).toContainText('手机上的页面已断开');
  await expect(phone.locator('.note').first()).toHaveText('重新开始后，原来的二维码还能用。');
  await expect(anywhere.locator('.on')).toHaveCount(0);
  await expect(phoneDot(page)).toHaveCount(0);
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));

  // One VPN only: its code alone, large. None: said before 开始.
  await open(page, '?wireguard');
  await button(page, '网络访问').click();
  await anywhere.click();
  await vpn.click();
  await button(page, '开始').click();
  await expect(phone.getByRole('img', { name: '连着 WireGuard 的手机扫这个二维码' })).toBeVisible();
  await expect(phone.locator('.card')).toHaveCount(0);
  await expect(phone.locator('.address')).toHaveText('http://10.0.0.2:51234/');
  await button(page, '停止').click();
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
  await open(page);
  await button(page, '网络访问').click();
  await anywhere.click();
  await vpn.click();
  await expect(phone.locator('.note.caution')).toHaveText('这台电脑还没连上 Tailscale 或 WireGuard。');
});

test('网络访问: the VPN page\'s codes come and go with the VPNs while it is on', async ({ page }) => {
  await open(page);
  // Off a tailnet at first; then on it, then off it again: the status asked every ten seconds says which.
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const real = shell.phoneStatus;
    const w = window as unknown as { on: boolean };
    w.on = false;
    const tailnet = (view: { vpnOpen?: boolean } | null) => view && { ...view, tailnet: w.on && view.vpnOpen ? 'http://100.76.55.73:51234/#k=9876543210abcdef9876543210abcdef' : null };
    shell.phoneStatus = async () => tailnet(await real());
  }, panelShell);
  // The page's ten seconds on a clock the test moves (installed now: the module lookup above reads real timings).
  await page.clock.install();
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await page.getByRole('radio', { name: '任何网络' }).click();
  await page.getByRole('radio', { name: 'Tailscale 等 VPN' }).click();
  await button(page, '开始').click();
  // On, but this computer on no VPN: said in the code's place, with 停止.
  await expect(phone.getByRole('status')).toContainText('没有连着 VPN');
  await expect(button(page, '停止')).toBeVisible();
  await page.evaluate(() => { (window as unknown as { on: boolean }).on = true; });
  await page.clock.fastForward(10_500);
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  await expect(phone.locator('.address')).toHaveText('http://100.76.55.73:51234/');
  await page.evaluate(() => { (window as unknown as { on: boolean }).on = false; });
  await page.clock.fastForward(10_500);
  await expect(phone.getByRole('status')).toContainText('没有连着 VPN');
  await expect(page.getByRole('radio', { name: 'Tailscale 等 VPN' }).locator('.on')).toHaveCount(1);
});

test('on the phone: a link without its key says so in the panel\'s place, not an empty panel', async ({ page }) => {
  await page.goto('/?keyless');
  await expect(page.getByRole('status')).toContainText('链接不完整');
  await expect(page.getByRole('status')).toContainText('# 后面的口令');
  await expect(page.locator('.dashboard')).toHaveCount(0);
  // Nothing behind the page is asked for: a release build has nothing there to answer, and its refusal went unheard
  // into the console (PHONE-13).
  await page.waitForTimeout(600);
  const asked = await page.evaluate(() => performance.getEntriesByType('resource').map((entry) => entry.name)
    .filter((name) => /fixtureBackend|phoneBackend/.test(name)));
  expect(asked).toEqual([]);
});

test('on the phone: a key no longer the server\'s, at the first reading, says so in the panel\'s place', async ({ page }) => {
  await servePhone(page, 'ffffffffffffffffffffffffffffffff');
  await page.goto('/#k=' + PHONE_KEY);
  await expect(page.getByRole('status').first()).toContainText('链接打不开');
  await expect(page.getByRole('status').first()).toContainText('链接已失效');
  await expect(page.locator('.dashboard')).toHaveCount(0);
  await expect(page.locator('.phone-problem')).toHaveCount(0);
  // The browser logs the refused request itself; nothing else may have gone wrong.
  errors.splice(0, errors.length, ...errors.filter((line) => !/Failed to load resource/.test(line)));
});

test('网络访问: 已复制链接 only once the clipboard took it; refused, the whole link to copy by hand', async ({ page }) => {
  await open(page);
  // The clipboard as the test says: refusing first, then taking it.
  await page.evaluate(() => {
    const state = { refuse: true, text: '' };
    Object.assign(window, { clipboardState: state });
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: (text: string) => (state.refuse ? Promise.reject(new Error('denied')) : Promise.resolve(void (state.text = text))) } });
  });
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page'), address = phone.locator('.address');
  await button(page, '开始').click();
  await expect(address).toHaveText('http://192.168.1.20:51234/');
  await address.click();
  await expect(address).not.toHaveText('已复制链接');
  const manual = phone.getByRole('textbox', { name: '完整链接' });
  await expect(manual).toHaveValue(/^http:\/\/192\.168\.1\.20:51234\/#k=/);
  await expect(manual).toBeFocused();
  expect(await manual.evaluate((input: HTMLInputElement) => input.selectionEnd! - input.selectionStart!)).toBe(await manual.evaluate((input: HTMLInputElement) => input.value.length));
  await page.evaluate(() => { (window as unknown as { clipboardState: { refuse: boolean } }).clipboardState.refuse = false; });
  await address.click();
  await expect(address).toHaveText('已复制链接');
  await expect(manual).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { clipboardState: { text: string } }).clipboardState.text)).toMatch(/#k=/);
});

test('网络访问 the first time says cloudflared is downloaded first', async ({ page }) => {
  await open(page, '?no-cloudflared');
  await button(page, '网络访问').click();
  await page.getByRole('radio', { name: '任何网络' }).click();
  await expect(page.locator('.phone-page .note', { hasText: 'cloudflared' })).toBeVisible();
  await expect(button(page, '下载并开始')).toBeVisible();
});

test('on the phone: a slow reading of the range before never takes the page back', async ({ page }) => {
  await servePhone(page);
  await page.goto('/#k=' + PHONE_KEY);
  await expect(page.locator('.stage .monitor')).toBeVisible();
  // Today's next reading is held back; the week is picked meanwhile and arrives at once.
  let release = () => {};
  const held = new Promise<void>((resolve) => { release = resolve; });
  await page.route('**/api/snapshot', async (route) => { await held; await route.fallback(); });
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  const ranges = page.getByRole('radiogroup', { name: '统计范围' });
  await ranges.getByRole('radio', { name: '近 7 天' }).click();
  await expect(page.locator('.stage .hero .range')).toHaveText('近 7 天');
  const amount = page.locator('.stage .hero .amount [data-value]');
  await page.waitForTimeout(600);
  const week = await amount.getAttribute('data-value');
  release();
  await page.waitForTimeout(600);
  await expect(ranges.getByRole('radio', { name: '近 7 天' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.stage .hero .range')).toHaveText('近 7 天');
  expect(await amount.getAttribute('data-value')).toBe(week);
});

test('on the phone: one reading at a time, and a computer out of reach or a stale link said at the foot', async ({ page }) => {
  const asked = await servePhone(page);
  await page.goto('/#k=' + PHONE_KEY);
  await expect(page.locator('.stage .monitor')).toBeVisible();
  // A slow computer: asking again while a reading is on its way sends nothing more.
  let slow = 0;
  await page.route('**/api/snapshot**', async (route) => { slow++; await new Promise((r) => setTimeout(r, 1500)); await route.fallback(); });
  const snapshots = () => asked.filter((path) => path.startsWith('/api/snapshot')).length;
  const before = snapshots();
  for (let i = 0; i < 4; i++) await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect.poll(snapshots).toBe(before + 1);
  expect(slow).toBe(1);
  await page.unroute('**/api/snapshot**');
  // Out of reach: said at the foot, the figures on screen kept.
  await page.route('**/api/snapshot**', (route) => route.abort('connectionrefused'));
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.locator('.phone-problem')).toContainText('连不上电脑');
  await expect(page.locator('.stage .card').first()).toBeVisible();
  await page.unroute('**/api/snapshot**');
  // A key the computer no longer has: scan again.
  await page.route('**/api/snapshot**', (route) => route.fulfill({ status: 403, body: 'key needed' }));
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.locator('.phone-problem')).toContainText('链接已失效');
  await page.unroute('**/api/snapshot**');
  // Cloudflare's answer when the public link has no computer behind it, and any other failure, each in its words.
  await page.route('**/api/snapshot**', (route) => route.fulfill({ status: 530, body: 'error code: 1033' }));
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.locator('.phone-problem')).toHaveText('外网链接连不上电脑：电脑可能睡着了、断了网，或者外网链接已关闭');
  await page.unroute('**/api/snapshot**');
  await page.route('**/api/snapshot**', (route) => route.fulfill({ status: 500, body: '' }));
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.locator('.phone-problem')).toHaveText('电脑暂时没有返回数据（HTTP 500），稍后会自动重试');
  await page.unroute('**/api/snapshot**');
  // Back in reach: the line goes.
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.locator('.phone-problem')).toHaveCount(0);
  // The browser logs the refused requests itself; nothing else may have gone wrong.
  const expected = (line: string) => /Failed to load resource|Could not connect/.test(line);
  errors.splice(0, errors.length, ...errors.filter((line) => !expected(line)));
});

test('the share page: the picture on the left, the settings and actions in a column beside it, level at both ends', async ({ page }) => {
  await open(page, '?mac');
  await button(page, '分享用量图').click();
  await expect(page.locator('.stage img')).toBeVisible();
  const box = async (selector: string) => (await page.locator(selector).first().boundingBox())!;
  const layout = async () => {
    const stage = await box('.stage'), picture = await box('.stage img'), rule = await box('.share-page .rule');
    const settings = await page.locator('.setting').evaluateAll((all) => all.map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width]; }));
    const actions = await page.locator('.action').evaluateAll((all) => all.map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.bottom]; }));
    return { stage, picture, rule, settings, actions };
  };
  // Measured once the page has slid in and stopped moving.
  let before = await layout();
  await expect(async () => {
    const now = await layout();
    const still = JSON.stringify(now) === JSON.stringify(before);
    before = now;
    expect(still).toBe(true);
  }).toPass({ intervals: [150] });
  const { stage, picture, rule, settings, actions } = before;
  // The picture whole and centred on its stage.
  expect(Math.abs(picture.x + picture.width / 2 - (stage.x + stage.width / 2))).toBeLessThanOrEqual(1);
  expect(Math.abs(picture.y + picture.height / 2 - (stage.y + stage.height / 2))).toBeLessThanOrEqual(1);
  expect(picture.height).toBeLessThanOrEqual(stage.height);
  expect(picture.width).toBeLessThanOrEqual(stage.width);
  // The stage from the rule's left end, the column to its right end; level at the top with the first setting and at
  // the foot with the last action.
  expect(Math.abs(stage.x - rule.x)).toBeLessThanOrEqual(0.5);
  expect(settings).toHaveLength(4);
  const [column, top, width] = settings[0];
  expect(Math.abs(column + width - (rule.x + rule.width))).toBeLessThanOrEqual(0.5);
  expect(Math.abs(top - stage.y)).toBeLessThanOrEqual(0.5);
  expect(Math.abs(actions[actions.length - 1][3] - (stage.y + stage.height))).toBeLessThanOrEqual(0.5);
  // One under another, all of them on the column's edges: copy first and strongest, then save and share.
  for (const [x, , w] of [...settings, ...actions]) {
    expect(Math.abs(x - column)).toBeLessThanOrEqual(0.5);
    expect(Math.abs(w - width)).toBeLessThanOrEqual(0.5);
  }
  expect(actions).toHaveLength(3);
  for (let i = 1; i < actions.length; i++) expect(actions[i][1]).toBeGreaterThan(actions[i - 1][3]);
  await expect(page.locator('.action').first()).toHaveClass(/primary/);
  await expect(page.locator('.action').first()).toContainText('复制图片');
  // Fewer tools change the picture and nothing around it.
  await button(page, '少一个').click();
  await button(page, '少一个').click();
  await expect(async () => {
    const after = await layout();
    expect(after.stage).toEqual(stage);
    expect(after.settings).toEqual(settings);
    expect(after.actions).toEqual(actions);
    expect(after.picture.width / after.picture.height).not.toBeCloseTo(picture.width / picture.height, 2);
  }).toPass();
});

test('a folded card unfolds where it is, and its arrow opens the tool', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  // 允许折叠 is a switch in 外观.
  await page.getByText('外观', { exact: true }).click();
  await page.getByRole('switch', { name: /^允许折叠/ }).click();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(page.locator('.model-name', { hasText: 'Opus 5.5' })).toHaveCount(0);
  // A click on the card unfolds it, the same click again folds it: never a second meaning.
  const fold = page.getByRole('button', { name: '展开 Claude 明细' });
  await fold.click();
  await expect(page.locator('.model-name', { hasText: 'Opus 5.5' })).toBeVisible();
  await page.getByRole('button', { name: '收起 Claude 明细' }).click();
  await expect(page.locator('.model-name', { hasText: 'Opus 5.5' })).toHaveCount(0);
  await expect(page.locator('.dashboard')).toBeVisible();
  // The arrow is the page's own button.
  await button(page, 'Claude 详情').click();
  await expect(page.getByRole('heading', { name: 'Claude', exact: true })).toBeVisible();
});

test('folded, a plan or API row opens where it is as a tool card does, and its arrow opens its page (FOLD-3)', async ({ page }) => {
  await open(page);
  // Not folding, a click on the row opens its page; a Max plan's three limits all show as bars (5 小时, 本周, Fable).
  const claude = page.locator('.slot[data-module="claude-subscription"]');
  await expect(claude.locator('.gauge-label')).toHaveText(['5 小时', '本周', 'Fable']);
  await expect(claude.locator('.enter')).toHaveCount(0);
  await claude.locator('.row').click();
  await expect(page.getByRole('heading', { name: 'Claude 订阅', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();

  await button(page, '主页模块与设置').click();
  await page.getByText('外观', { exact: true }).click();
  await page.getByRole('switch', { name: /^允许折叠/ }).click();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await page.locator('.rows-fold[data-section="home-plans"]').click();
  // Folded: the title and one line of bars, a bar a window like a one-limit plan's (用户：订阅这里也很丑), their names
  // and shares in its label; none of the page's facts.
  const row = page.getByRole('button', { name: '展开 Claude 订阅 明细' });
  await expect(row).toHaveAttribute('aria-expanded', 'false');
  await expect(claude.locator('.summary .gauge')).toHaveCount(3);
  await expect(claude.locator('.summary')).toHaveAttribute('aria-label', /Fable/);
  // The row's name says what a click does; the bars a screen reader can't reach inside the button are its description
  // (R15-25): its figure and each window's name and share.
  const said = await row.evaluate((el) => document.getElementById(el.getAttribute('aria-describedby') ?? '')?.textContent ?? '');
  const figure = (await claude.locator('.title-line .value').textContent())!.trim();
  expect(said.startsWith(figure.replace(/\s+/g, ' '))).toBe(true);
  for (const window of ['5 小时', '本周', 'Fable']) expect(said).toMatch(new RegExp(`${window} \\d+(\\.\\d+)?%`));
  await expect(row).toHaveAccessibleDescription(said);
  await expect(claude.locator('.pair')).toHaveCount(0);
  await expect(claude.locator('.facts')).toHaveCount(0);
  // A click unfolds it in place, the same click folds it again: the page isn't opened.
  await row.click();
  await expect(page.getByRole('button', { name: '收起 Claude 订阅 明细' })).toHaveAttribute('aria-expanded', 'true');
  await expect(claude.locator('.pair .gauge-label')).toHaveText(['5 小时', '本周', 'Fable']);
  await expect(claude.locator('.fact-label')).toContainText(['本周', 'Fable', '5 小时', '额外用量']);
  // Unfolded, the facts are said after its name too.
  await expect(page.getByRole('button', { name: '收起 Claude 订阅 明细' })).toHaveAccessibleDescription(/Fable \d+(\.\d+)?%.*额外用量/);
  await expect(page.locator('.dashboard')).toBeVisible();
  await page.getByRole('button', { name: '收起 Claude 订阅 明细' }).click();
  await expect(claude.locator('.facts')).toHaveCount(0);
  // An API row too: its keys read in place.
  await page.locator('.rows-fold[data-section="home-apis"]').click();
  await page.getByRole('button', { name: '展开 DeepSeek API 明细' }).click();
  await expect(page.locator('.slot[data-module="deepseek"] .fact-label')).toHaveText(['默认', 'demo']);
  // The arrow is the page's own button; back on the homepage, what was open stays open.
  await button(page, 'Claude 订阅 详情').click();
  await expect(page.getByRole('heading', { name: 'Claude 订阅', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.slot[data-module="deepseek"] .facts')).toBeVisible();
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem('starmeter.expanded') ?? '{}').lists)).toContain('row:deepseek');
});

test('a long model name in tool details leaves the missing price warning readable', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const snapshot = backend.snapshot;
    backend.snapshot = async () => {
      const shot = await snapshot();
      const provider = shot.dashboard?.providers.find(p => p.id === 'claude');
      if (provider) Object.assign(provider.models[0], {
        name: 'custom-routing/extended-thinking-preview-20261201', priceNote: '12 次未定价',
      });
      return shot;
    };
  });
  await page.getByRole('radio', { name: '模型' }).click();
  await page.getByRole('radio', { name: '工具' }).click();
  await button(page, 'Claude 详情').click();
  const label = page.locator('.page .model-name').first();
  await expect(label).toContainText('12 次未定价');
  expect(await label.evaluate(el => {
    const row = el.closest('.model')!.getBoundingClientRect();
    const note = el.lastElementChild!.getBoundingClientRect();
    const amount = el.nextElementSibling!.getBoundingClientRect();
    return { note: note.right <= amount.left, amount: amount.right <= row.right + 1 };
  })).toEqual({ note: true, amount: true });
});

test('a tool card opens its page: figures, its trend, every model, without settings', async ({ page }) => {
  await open(page);
  await button(page, 'Claude 详情').click();
  await expect(page.getByRole('heading', { name: 'Claude', exact: true })).toBeVisible();
  await expect(page.locator('.figure-name')).toHaveText(['Token', '请求', '缓存', '输出', '会话']);
  await expect(page.locator('.page .trend path')).toHaveCount(2);
  await expect(page.locator('.page .model-name')).toHaveText(['Opus 5.5', 'Fable 5.2', 'Haiku 5.5']);
  await expect(page.locator('.page .section', { hasText: '设置' })).toHaveCount(0);
  await expect(page.getByText('选择 Claude 数据目录…')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  // A gateway's page names its clients; a card grouped by model has no page.
  await button(page, 'Magpie 详情').click();
  await expect(page.locator('.page .clients')).toContainText('客户端');
  await page.keyboard.press('Escape');
  await page.getByRole('radio', { name: '模型' }).click();
  await expect(page.locator('.card .name').first()).toHaveText('Claude Opus 5.5');
  await expect(page.locator('.card .open')).toHaveCount(0);
});

test('pinned, a row\'s page fits its own rows, and the homepage keeps its size', async ({ page }) => {
  await open(page);
  const height = async () => (await page.locator('.window').boundingBox())!.height;
  await page.locator('.row', { hasText: 'Kimi API' }).first().click();
  await expect(page.locator('.page h2.title')).toHaveText('Kimi API');
  await page.waitForTimeout(400);
  const own = await height();
  await page.keyboard.press('Escape');
  await button(page, '钉住面板').click();
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-resized', { detail: { width: 400, height: 760 } })));
  await expect(page.locator('.window')).toHaveCSS('height', '760px');
  // Pinned, 实时 comes in with its first reading.
  await expect(page.locator('.panel-live')).toBeVisible();
  await page.locator('.row', { hasText: 'Kimi API' }).first().click();
  await expect(page.locator('.page h2.title')).toHaveText('Kimi API');
  // Its own height, not the 760 the homepage was sized to; the width stays the panel's.
  await expect.poll(height).toBeLessThan(own + 3);
  expect(await height()).toBeGreaterThan(own - 3);
  await expect(page.locator('.window')).toHaveCSS('width', '400px');
  await page.keyboard.press('Escape');
  await expect(page.locator('.window')).toHaveCSS('height', '760px');
});

test('pinned, the share page takes its own height and gives the panel back its size', async ({ page }) => {
  await open(page);
  await button(page, '钉住面板').click();
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-resized', { detail: { width: 400, height: 300 } })));
  await expect(page.locator('.window')).toHaveCSS('height', '300px');
  await button(page, '分享用量图').click();
  await page.locator('.share-page .stage img').waitFor();
  // As tall as the picture beside its controls, not the 300 the panel was sized to.
  await expect.poll(async () => (await page.locator('.window').boundingBox())!.height).toBeGreaterThan(330);
  await page.keyboard.press('Escape');
  await expect(page.locator('.window')).toHaveCSS('height', '300px');
  await expect(page.locator('.window')).toHaveCSS('width', '400px');
});

test('卡片: a long estimate (全部\'s thousands) keeps the dots beside it, never drawn over them', async ({ page }) => {
  await open(page);
  const laid = await page.evaluate(async () => {
    const { heroLayout, HERO_DOTS } = await import('/src/lib/shareCard.ts');
    const { WIDTH } = await import('/src/lib/shareCommon.ts');
    const ctx = document.createElement('canvas').getContext('2d')!;
    return { WIDTH, HERO_DOTS, sums: ['21.78', '9,100.46', '22,679.02', '283,487.69', '9,876,543.21'].map((figure) => {
      const { size, right, dots } = heroLayout(ctx, { symbol: '$', figure }, 100);
      return { figure, size, right, dots };
    }) };
  });
  for (const { figure, size, right, dots } of laid.sums) {
    // The dots start after the sum, a gap between, at most 170 wide from the right edge; a short sum keeps nearly all.
    if (dots) expect(dots.x, figure).toBeGreaterThanOrEqual(Math.max(laid.WIDTH - 170, right + 12));
    if (figure === '21.78') expect(dots!.w, figure).toBeGreaterThanOrEqual(150);
    // Up to hundreds of thousands, the sum is fitted to leave the dots their room, still large.
    if (figure !== '9,876,543.21') {
      expect(dots!.w, figure).toBeGreaterThanOrEqual(laid.HERO_DOTS);
      expect(size, figure).toBeGreaterThanOrEqual(44);
    }
  }
});

test('the share picture\'s cache share is the tools\' cache reads over their cache-eligible input', async ({ page }) => {
  await open(page);
  const cache = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { poster } = await import('/src/lib/sharePoster.ts');
    const d = (await backend.snapshot()).dashboard!;
    const [a, b] = d.providers;
    // Each 100 tokens of cache-eligible input, one all read from the cache, one none; the first also wrote a lot.
    const one = { ...a, counted: undefined, summaryIncluded: true, available: true, tokens: 10_000, output: 9900, cache: 1, cacheInputs: 100 };
    const two = { ...b, counted: undefined, summaryIncluded: true, available: true, tokens: 100, output: 0, cache: 0, cacheInputs: 100 };
    return (await poster({ ...d, providers: [one, two] }, '#000')).cache;
  });
  expect(cache).toBe('50.0%');
});

test('leaving the share page before its picture is drawn leaves no picture in memory', async ({ page }) => {
  // Every object URL made and released, counted on the page.
  await page.addInitScript(() => {
    const live = new Set<string>();
    const make = URL.createObjectURL.bind(URL), drop = URL.revokeObjectURL.bind(URL);
    URL.createObjectURL = (object: Blob | MediaSource) => { const url = make(object); live.add(url); return url; };
    URL.revokeObjectURL = (url: string) => { live.delete(url); drop(url); };
    Object.assign(window, { liveUrls: live });
    // A slow encoder, so the page is left while the picture is still being made.
    const encode = HTMLCanvasElement.prototype.toBlob;
    HTMLCanvasElement.prototype.toBlob = function (this: HTMLCanvasElement, ...args: Parameters<HTMLCanvasElement['toBlob']>) {
      setTimeout(() => encode.apply(this, args), 800);
    };
  });
  await open(page);
  const held = () => page.evaluate(() => (window as unknown as { liveUrls: Set<string> }).liveUrls.size);
  const before = await held();
  for (let i = 0; i < 2; i++) {
    await button(page, '分享用量图').click();
    await page.keyboard.press('Escape');
    await expect(page.locator('.share-page')).toHaveCount(0);
  }
  await page.waitForTimeout(2500);
  await expect.poll(held).toBe(before);
  // Chosen again while the page is open, a picture drawn meanwhile is kept, and released when the page goes.
  await button(page, '分享用量图').click();
  await expect(page.locator('.share-page .stage img')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.share-page')).toHaveCount(0);
  await expect.poll(held).toBe(before);
  // A style picked, another, and the first again before either is drawn: the two drawings of the first are one too
  // many, and the spare goes.
  await button(page, '分享用量图').click();
  await expect(page.locator('.share-page .stage img')).toBeVisible();
  for (const style of ['报刊', '卡片', '报刊']) {
    await page.getByRole('button', { name: /^风格/ }).click();
    await page.getByRole('option', { name: style, exact: true }).click();
  }
  await page.waitForTimeout(3000);
  await page.keyboard.press('Escape');
  await expect(page.locator('.share-page')).toHaveCount(0);
  await expect.poll(held).toBe(before);
});

test('back on a range seen before, the share page draws its figures as they are now', async ({ page }) => {
  await open(page);
  await button(page, '分享用量图').click();
  const preview = page.locator('.stage img');
  await expect(preview).toBeVisible();
  const first = await preview.getAttribute('src');
  await page.getByRole('button', { name: /^时间范围/ }).click();
  await page.getByRole('option', { name: '近 7 天', exact: true }).click();
  await expect(page.locator('.share-page .title')).toHaveText('分享用量图近 7 天');
  // Today grows meanwhile (pinned readings add to it in the fixtures), then today is picked again.
  await page.evaluate(async () => { const { backend } = await import('/src/lib/backend.ts'); await backend.action(['refresh-live']); });
  await page.getByRole('button', { name: /^时间范围/ }).click();
  await page.getByRole('option', { name: '今天', exact: true }).click();
  await expect(page.locator('.share-page .title')).toHaveText('分享用量图今天');
  await expect(page.getByRole('button', { name: '复制图片' })).toBeEnabled();
  await expect(preview).not.toHaveAttribute('src', first!);
  // What it would export is the very picture the page draws when opened afresh, byte for byte.
  const bytes = () => preview.evaluate(async (img: HTMLImageElement) => {
    const data = new Uint8Array(await (await fetch(img.src)).arrayBuffer());
    const sum = await crypto.subtle.digest('SHA-256', data);
    return Array.from(new Uint8Array(sum)).map((b) => b.toString(16).padStart(2, '0')).join('');
  });
  const exported = await bytes();
  await page.keyboard.press('Escape');
  await button(page, '分享用量图').click();
  await expect(page.getByRole('button', { name: '复制图片' })).toBeEnabled();
  expect(await bytes()).toBe(exported);
});

test('a source whose reading ends without figures is not waited for: the share page exports what came (SHARE-4)', async ({ page }) => {
  await open(page, '?pending-fails');
  await button(page, '分享用量图').click();
  const copy = page.getByRole('button', { name: '复制图片' });
  await expect(copy).toBeEnabled();
  // Magpie waits (待同步) as the week's figures come in, then its reading ends unavailable: the rest can go, on this
  // page, without opening it again.
  await page.getByRole('button', { name: /^时间范围/ }).click();
  await page.getByRole('option', { name: '近 7 天', exact: true }).click();
  await expect(page.locator('.share-page .title')).toHaveText('分享用量图近 7 天');
  await expect(copy).toBeEnabled();
});

test('the range menu closes when Tab or Shift+Tab leaves it, or the panel goes away, the choice as it was (MENU-1, MENU-2)', async ({ page }) => {
  await open(page);
  const trigger = page.getByRole('button', { name: /^统计范围/ });
  const menuOpen = () => page.evaluate(async () => (await import('/src/lib/ui.svelte.ts')).panel.menuOpen);
  for (const key of ['Tab', 'Shift+Tab']) {
    await trigger.focus();
    await page.keyboard.press('Enter');
    await expect(trigger).toHaveAttribute('aria-expanded', 'true');
    // The arrows still move through the choices while it is open.
    await page.keyboard.press('ArrowDown');
    await expect(page.locator('.option.lit')).toHaveText('昨天');
    await page.keyboard.press(key);
    await expect(trigger).toHaveAttribute('aria-expanded', 'false');
    await expect(page.getByRole('listbox')).toHaveCount(0);
    await expect(trigger).toContainText('今天');
    // No longer holding the refreshes back.
    expect(await menuOpen()).toBe(false);
  }
  // The panel going away while the menu is open (a click on the desktop hides it): opened again, the menu is folded,
  // the range as it was (MENU-2).
  await trigger.click();
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await expect(trigger).toContainText('今天');
  expect(await menuOpen()).toBe(false);
});

test('the range menu is gone at once when the panel goes away, so it does not flash as the panel opens again (MENU-4)', async ({ page }) => {
  await open(page);
  const trigger = page.getByRole('button', { name: /^统计范围/ });
  // The panel hidden (a click on the desktop): its window loses the focus. The menu is gone in that same moment, not
  // fading out: a hidden window stops the fade halfway, and the rest of it played as the panel opened again.
  await trigger.click();
  await expect(page.getByRole('listbox')).toBeVisible();
  const left = await page.evaluate(async () => {
    window.dispatchEvent(new Event('blur'));
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
    return [...document.querySelectorAll('.dropdown .menu')].filter((menu) => getComputedStyle(menu).display !== 'none').length;
  });
  expect(left).toBe(0);
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  // The host's closing (it lets go of the focus) does the same.
  await trigger.click();
  await expect(page.getByRole('listbox')).toBeVisible();
  const after = await page.evaluate(async () => {
    (document.activeElement as HTMLElement | null)?.blur();
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
    return [...document.querySelectorAll('.dropdown .menu')].filter((menu) => getComputedStyle(menu).display !== 'none').length;
  });
  expect(after).toBe(0);
  // Opened again, it opens as ever; a choice made in the panel still folds it with its short fade.
  await trigger.click();
  await expect(page.getByRole('listbox')).toBeVisible();
  await page.getByRole('option', { name: '昨天' }).click();
  await expect(trigger).toContainText('昨天');
  await expect(page.getByRole('listbox')).toHaveCount(0);
});

test('moving through the range menu with the arrows tells assistive technology which choice is lit (MENU-5)', async ({ page }) => {
  await open(page);
  const trigger = page.getByRole('button', { name: /^统计范围/ });
  const list = page.getByRole('listbox');
  /** The option the list names as its active one. */
  const active = async () => {
    const id = await list.getAttribute('aria-activedescendant');
    return id ? page.locator(`[id="${id}"]`).textContent().then((text) => text?.trim()) : null;
  };
  await trigger.focus();
  await page.keyboard.press('Enter');
  await expect(list).toBeFocused();
  expect(await active()).toBe('今天');
  for (const choice of ['昨天', '近 24 小时', '近 7 天']) {
    await page.keyboard.press('ArrowDown');
    await expect(page.locator('.option.lit')).toHaveText(choice);
    expect(await active()).toBe(choice);
    await expect(list).toBeFocused();
  }
  // The current choice is still the one marked selected; Esc leaves it.
  await expect(page.getByRole('option', { name: '今天' })).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Escape');
  await expect(trigger).toContainText('今天');
  // Return picks the lit one.
  await page.keyboard.press('Enter');
  for (let i = 0; i < 3; i++) await page.keyboard.press('ArrowDown');
  expect(await active()).toBe('近 7 天');
  await page.keyboard.press('Enter');
  await expect(trigger).toContainText('近 7 天');
  // Two menus on one page name their options apart.
  await page.keyboard.press('Enter');
  const ids = await page.locator('.dropdown .option').evaluateAll((all) => all.map((option) => option.id));
  expect(new Set(ids).size).toBe(ids.length);
  await page.keyboard.press('Escape');
});

test('the range menu gives the focus back to its button when Esc or Return closes it, so Return opens it again (MENU-3)', async ({ page }) => {
  await open(page);
  const trigger = page.getByRole('button', { name: /^统计范围/ });
  await trigger.focus();
  await page.keyboard.press('Enter');
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Escape');
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await expect(trigger).toContainText('今天');
  await expect(trigger).toBeFocused();
  // Return opens it again straight away; the arrows and Return choose 昨天, and the focus is back on the button.
  await page.keyboard.press('Enter');
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await expect(trigger).toContainText('昨天');
  await expect(trigger).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Escape');
  await expect(trigger).toBeFocused();
  // A click on the button closes the menu it opened, and it stays closed.
  await trigger.click();
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  await trigger.click();
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
  await page.waitForTimeout(200);
  await expect(trigger).toHaveAttribute('aria-expanded', 'false');
});

test('the share page picks its range, the homepage\'s own, and draws that range', async ({ page }) => {
  await open(page);
  await button(page, '分享用量图').click();
  const preview = page.locator('.stage img');
  await expect(preview).toBeVisible();
  const today = await preview.getAttribute('src');
  const copy = page.getByRole('button', { name: '复制图片' });
  await expect(copy).toBeEnabled();
  await choose(page, /^时间范围/, '近 7 天');
  // Until the week's picture is drawn, nothing gives away today's under the week's name.
  await expect(copy).toBeDisabled();
  await expect(page.locator('.share-page .title')).toHaveText('分享用量图近 7 天');
  await expect(preview).not.toHaveAttribute('src', today!);
  await expect(copy).toBeEnabled();
  await page.keyboard.press('Escape');
  await expect(page.locator('.picker .current')).toHaveText('近 7 天');
});

test('sharing previews the picture in each style, then copies or saves it', async ({ page }) => {
  await open(page);
  await button(page, '分享用量图').click();
  await expect(page.locator('.share-page .title')).toHaveText('分享用量图今天');
  const preview = page.locator('.stage img');
  // Every style draws, each with its own picture.
  const sources = new Set<string>();
  for (const name of ['卡片', '报刊', '夜空', '地铁', '织物', '终端']) {
    if (name !== (await page.getByRole('button', { name: /^风格 · / }).locator('.current').textContent())) await choose(page, /^风格/, name);
    await expect(page.getByRole('button', { name: /^风格 · / }).locator('.current')).toHaveText(name);
    await expect(preview).toHaveAttribute('alt', new RegExp('^' + name));
    sources.add((await preview.getAttribute('src'))!);
  }
  expect(sources.size).toBe(6);
  // The picture is the poster itself, shown small (enough to see its look) and never cropped; light or dark is chosen
  // beside it.
  const size = await preview.evaluate((img: HTMLImageElement) => [img.naturalWidth, img.naturalHeight, img.width, img.height]);
  expect(size[0]).toBe(1260);
  expect(size[2]).toBeLessThanOrEqual(172);
  const light = await preview.getAttribute('src');
  await page.getByRole('radio', { name: '深色' }).click();
  await expect(preview).not.toHaveAttribute('src', light!);
  expect(Math.abs(size[2] / size[3] - size[0] / size[1])).toBeLessThan(0.01);
  await button(page, '复制图片').click();
  await expect(page.locator('.action.primary')).toHaveText('已复制');
  await expect(page.locator('.action.primary')).toHaveText('复制图片', { timeout: 4000 });
  await button(page, '保存…').click();
  await expect(page.locator('.action', { hasText: '已保存' })).toBeVisible();
  // The chosen style is remembered, and Esc goes back home.
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
  await button(page, '分享用量图').click();
  await expect(page.getByRole('button', { name: /^风格 · / }).locator('.current')).toHaveText('终端');
  await expect(page.getByRole('radio', { name: '深色' })).toHaveAttribute('aria-checked', 'true');
});

test('the share picture gives rows to as many tools as asked, the ones that used the most, and folds the rest', async ({ page }) => {
  await open(page);
  // In the picture's own terms: the tools listed, in homepage order, and 其他工具 holding what Summary counts of the rest.
  const posters = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { poster } = await import('/src/lib/sharePoster.ts');
    const { dashboard } = await backend.snapshot();
    const result: Record<number, { names: string[]; other: string | null; members: string[] }> = {};
    for (const n of [1, 3, 6]) {
      const p = await poster(dashboard, '#000', n);
      const other = p.tools.find((tool) => tool.id === 'other');
      result[n] = { names: p.tools.filter((tool) => tool.id !== 'other').map((tool) => tool.name), other: other?.cost ?? null, members: other?.members.map((m) => m.name) ?? [] };
    }
    return result;
  });
  expect(posters[1].names).toEqual(['Claude']);
  expect(posters[1].other).toBe('$9.13');
  expect(posters[3].names).toEqual(['Claude', 'ChatGPT', 'Magpie']);
  expect(posters[3].members).toEqual(['Grok Build', 'Gemini', 'OpenCode', 'Qoder']);
  expect(posters[6].names).toHaveLength(6);
  expect(posters[6].members).toEqual(['Qoder']);
  // On the page: a stepper, 3 until changed, each click redraws, no further than the tools used (7 here, six at most),
  // and the choice is remembered.
  await button(page, '分享用量图').click();
  const preview = page.locator('.stage img'), count = page.locator('.stepper .count');
  const fewer = button(page, '少一个'), more = button(page, '多一个');
  await expect(count).toHaveText('3');
  await expect(preview).toBeVisible();
  const tall = await preview.evaluate((img: HTMLImageElement) => img.naturalHeight);
  await fewer.click();
  await fewer.click();
  await expect(count).toHaveText('1');
  await expect(fewer).toBeDisabled();
  await expect.poll(() => preview.evaluate((img: HTMLImageElement) => img.naturalHeight)).toBeLessThan(tall);
  for (let i = 0; i < 7; i++) if (await more.isEnabled()) await more.click();
  await expect(count).toHaveText('6');
  await expect(more).toBeDisabled();
  await fewer.click();
  await page.keyboard.press('Escape');
  await button(page, '分享用量图').click();
  await expect(count).toHaveText('5');
  // A range with a single tool: one, and nothing to step to.
  await choose(page, /^时间范围/, '昨天');
  await expect(async () => {
    const used = await page.evaluate(async () => { const { backend } = await import('/src/lib/backend.ts'); return (await backend.snapshot()).dashboard?.providers.filter((p) => p.tokens > 0 || p.requests > 0).length; });
    expect(await count.textContent()).toBe(String(Math.min(5, used ?? 0)));
  }).toPass();
});

/** Whether the tour's lit area lies over the first element the selector finds. */
async function lit(page: Page, selector: string) {
  return page.evaluate((selector) => {
    const hole = document.querySelector('.guide .hole')?.getBoundingClientRect(), part = document.querySelector(selector)?.getBoundingClientRect();
    if (!hole || !part) return false;
    return hole.left <= part.left + 1 && hole.top <= part.top + 1 && hole.right >= part.right - 1 && hole.bottom >= part.bottom - 1;
  }, selector);
}
/** The tour's stops in order, read by walking it with its primary button; the tour is left at its last stop. */
async function walk(page: Page): Promise<string[]> {
  const titles: string[] = [];
  const guide = page.locator('.guide');
  for (let i = 0; i < 10; i++) {
    const title = (await guide.locator('h2').textContent())!;
    titles.push(title);
    const primary = guide.locator('.step.primary');
    if (!(await guide.locator('.skip').count())) break;
    await primary.click();
    await expect(guide.locator('h2')).not.toHaveText(title);
  }
  return titles;
}
const READY_STOPS = ['欢迎使用 Starmeter', '用量总览', '统计范围', '每个工具一张卡', '订阅额度和 API 余额', '四个按钮'];
const seen = (page: Page) => page.evaluate(() => localStorage.getItem('starmeter.guide'));

test.describe('新手指引', () => {
  test('with usage: six stops, each lighting its part, Esc skips, and 通用 shows it again', async ({ page }) => {
    // In a browser only when asked; the app shows it the first time the panel opens.
    await open(page);
    await expect(page.locator('.guide')).toHaveCount(0);
    await open(page, '?guide');
    const guide = page.locator('.guide');
    await expect(guide.locator('h2')).toHaveText('欢迎使用 Starmeter');
    await expect(guide.locator('.hole')).toHaveCount(0);
    await button(page, '开始').click();
    const stops: [string, string][] = [['用量总览', '.heatmap'], ['统计范围', '.summary .picker'], ['每个工具一张卡', '.cards .tabs'],
      ['订阅额度和 API 余额', '.rows .row[data-key="chatgpt"]'], ['四个按钮', '.summary .buttons .slot']];
    for (const [i, [title, part]] of stops.entries()) {
      await expect(guide.locator('h2')).toHaveText(title);
      await expect(guide.locator('.count')).toHaveText(`${i + 1} / ${stops.length}`);
      await expect.poll(() => lit(page, part)).toBe(true);
      if (title === '订阅额度和 API 余额') {
        // The plan rows, not 工具更新 or Komari further down.
        await expect.poll(() => lit(page, '.rows .row[data-key="updates"]')).toBe(false);
        await expect.poll(() => lit(page, '.rows .row[data-key="komari"]')).toBe(false);
      }
      // The parts under the dim take no clicks while the tour is on: the gear leaves the page as it is.
      if (i === stops.length - 1) {
        const gear = (await button(page, '主页模块与设置').boundingBox())!;
        await page.mouse.click(gear.x + gear.width / 2, gear.y + gear.height / 2);
        await expect(page.locator('.dashboard')).toBeVisible();
        await expect(guide.locator('.later')).toContainText('齿轮 → 通用 → 新手指引');
      }
      await page.keyboard.press(i === 0 ? 'ArrowRight' : 'Enter');
      if (i === 0) { await expect(guide.locator('h2')).toHaveText(stops[1][0]); await page.keyboard.press('ArrowLeft'); await expect(guide.locator('h2')).toHaveText(title); await button(page, '下一步').click(); }
    }
    await expect(guide).toHaveCount(0);
    expect(await seen(page)).toBe('1');
    // Again from 通用 → 帮助: back on the homepage; Esc skips it there without leaving the homepage.
    await button(page, '主页模块与设置').click();
    await page.getByText('通用', { exact: true }).click();
    await page.getByRole('button', { name: '新手指引' }).click();
    await expect(guide.locator('h2')).toHaveText('欢迎使用 Starmeter');
    await expect(page.locator('.dashboard')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(guide).toHaveCount(0);
    await expect(page.locator('.dashboard')).toBeVisible();
  });

  test('while the first readings come: the same stops, and the figures said to appear by themselves', async ({ page }) => {
    await open(page, '?fixture=pending&guide');
    expect(await walk(page)).toEqual(READY_STOPS);
    await button(page, '上一步').click();
    for (let i = 0; i < 3; i++) await button(page, '上一步').click();
    await expect(page.locator('.guide h2')).toHaveText('用量总览');
    await expect(page.locator('.guide .body')).toContainText('第一次读取要一点时间');
  });

  test('with nothing found: it says so, points to the gear, and opens 主页模块 from its last stop', async ({ page }) => {
    await open(page, '?fixture=empty&guide');
    const guide = page.locator('.guide');
    expect(await walk(page)).toEqual(['欢迎使用 Starmeter', '还没有用量', '选择要读的工具']);
    await expect(guide.locator('.count')).toHaveText('2 / 2');
    await expect.poll(() => lit(page, '.summary .buttons > .slot:nth-child(2)')).toBe(true);
    await expect(button(page, '下一步')).toHaveCount(0);
    // 稍后 ends it on the homepage, seen.
    await button(page, '稍后').click();
    await expect(guide).toHaveCount(0);
    await expect(page.locator('.dashboard')).toBeVisible();
    expect(await seen(page)).toBe('1');
    // Shown again, its last button opens the grid where the tools are chosen.
    await open(page, '?fixture=empty&guide');
    await walk(page);
    await button(page, '打开主页模块').click();
    await expect(guide).toHaveCount(0);
    await expect(page.locator('.modules')).toBeVisible();
  });

  /** Summary turned off, then the tour from 通用 (the browser's choices last until the page reloads). */
  async function withoutSummary(page: Page, query: string) {
    await open(page, query);
    await page.evaluate(async () => { const { backend } = await import('/src/lib/backend.ts'); await backend.action(['set-module', 'summary', 'false']); });
    await expect(page.locator('.summary .figure')).toHaveCount(0);
    await button(page, '主页模块与设置').click();
    await page.getByText('通用', { exact: true }).click();
    await page.getByRole('button', { name: '新手指引' }).click();
    await expect(page.locator('.guide h2')).toHaveText('欢迎使用 Starmeter');
  }

  test('with nothing found and Summary off, the words still say so, over the whole panel', async ({ page }) => {
    await withoutSummary(page, '?fixture=empty');
    await button(page, '开始').click();
    await expect(page.locator('.guide h2')).toHaveText('还没有用量');
    await expect(page.locator('.guide .hole')).toHaveCount(0);
  });

  test('with usage and Summary off, the summary stop is left out, the heatmap still there or not', async ({ page }) => {
    await withoutSummary(page, '');
    await expect(page.locator('.heatmap')).toBeVisible();
    expect(await walk(page)).toEqual(READY_STOPS.filter((t) => t !== '用量总览'));
  });

  test('tools going or coming during the tour turn it to the stops that fit', async ({ page }) => {
    await open(page, '?guide');
    await button(page, '开始').click();
    await expect(page.locator('.guide h2')).toHaveText('用量总览');
    const set = (keys: string[], on: boolean) => page.evaluate(async ({ keys, on }) => {
      const { backend } = await import('/src/lib/backend.ts');
      for (const key of keys) await backend.action(['set-module', key, on ? 'true' : 'false']);
    }, { keys, on });
    await set(['magpie', 'codex', 'claude', 'cursor', 'gemini', 'opencode', 'qoder'], false);
    await expect(page.locator('.guide h2')).toHaveText('还没有用量');
    await expect(page.locator('.guide .count')).toHaveText('1 / 2');
    await set(['claude'], true);
    await expect(page.locator('.guide h2')).toHaveText('用量总览');
    await expect(page.locator('.guide .count')).toHaveText('1 / 5');
  });

  test('as the app runs it: once, on the first opening; shown is seen, even closed halfway', async ({ page }) => {
    await open(page, '?firstrun');
    await expect(page.locator('.guide h2')).toHaveText('欢迎使用 Starmeter');
    // Noted as soon as it shows (the app keeps it where both panels read it).
    expect(await seen(page)).toBe('1');
    await button(page, '开始').click();
    // Closed halfway (a new page load is a new opening): it doesn't come back.
    await open(page, '?firstrun');
    await page.waitForTimeout(900);
    await expect(page.locator('.guide')).toHaveCount(0);
    // Asked for again, it shows again.
    await button(page, '主页模块与设置').click();
    await page.getByText('通用', { exact: true }).click();
    await page.getByRole('button', { name: '新手指引' }).click();
    await expect(page.locator('.guide h2')).toHaveText('欢迎使用 Starmeter');
    // Opened on the module grid (right-click 主页模块…), it waits for the homepage.
    await page.evaluate(() => localStorage.removeItem('starmeter.guide'));
    await open(page, '?firstrun&modules').catch(() => {});
    await expect(page.locator('.modules')).toBeVisible();
    await page.waitForTimeout(900);
    await expect(page.locator('.guide')).toHaveCount(0);
  });
});

test('failures and first-run states say so', async ({ page }) => {
  await open(page, '?fixture=failed');
  await expect(page.locator('.card-note', { hasText: '刷新失败 · 保留原数据' })).toBeVisible();
  await expect(page.locator('.note')).toContainText('部分图表数据不可用');
  await expect(page.locator('.row', { hasText: 'Claude 订阅' })).toContainText('刷新失败');
  await open(page, '?fixture=pending');
  await expect(page.locator('.waiting').first()).toHaveText('等待可用数据');
  await expect(page.locator('.caption')).toHaveText('待同步');
  // Nothing read yet: the trend's grid alone, no scale or flat line that would read as no usage.
  await expect(page.locator('.axis')).toHaveCount(0);
  await expect(page.locator('.chart path')).toHaveCount(0);
});

test('with reduced motion, pages still change and nothing animates forever', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page);
  await page.locator('.row', { hasText: 'Kimi API' }).click();
  await expect(page.locator('.page h2.title')).toHaveText('Kimi API');
  await page.keyboard.press('Escape');
  await expect(page.locator('.dashboard')).toBeVisible();
});

test.describe('header icons', () => {
  test.use({ deviceScaleFactor: 2 });
  test('sit on one line by the centre the eye sees (shape and ink), within 0.25pt', async ({ page }) => {
    await open(page);
    // A plain white backdrop, so ink is everything darker than it.
    await page.addStyleTag({ content: '.window { background: #fff !important; backdrop-filter: none !important } :root { --label: #000 }' });
    await page.mouse.move(5, 1650);
    await page.waitForTimeout(400);
    const { decodePng } = await import('./png');
    for (const label of ['主页模块与设置', '钉住面板', '分享用量图']) {
      const shot = decodePng(await button(page, label).screenshot());
      let minX = shot.width, maxX = -1, minY = shot.height, maxY = -1, mass = 0, sumY = 0;
      for (let y = 0; y < shot.height; y++) {
        for (let x = 0; x < shot.width; x++) {
          const i = (y * shot.width + x) * 4, ink = 1 - (shot.pixels[i] + shot.pixels[i + 1] + shot.pixels[i + 2]) / 765;
          if (ink <= 0.02) continue;
          minX = Math.min(minX, x); maxX = Math.max(maxX, x); minY = Math.min(minY, y); maxY = Math.max(maxY, y);
          mass += ink; sumY += ink * (y + 0.5);
        }
      }
      const eyeX = (minX + maxX + 1) / 2 / 2, eyeY = ((minY + maxY + 1) / 2 + sumY / mass) / 2 / 2;
      expect.soft(Math.abs(eyeX - shot.width / 4), `${label} across`).toBeLessThanOrEqual(0.25);
      expect.soft(Math.abs(eyeY - shot.height / 4), `${label} down`).toBeLessThanOrEqual(0.25);
    }
  });
});

test('the range picker is bare, as wide as its range, and opens its own menu under itself', async ({ page }) => {
  await open(page);
  const picker = page.locator('.picker .trigger');
  await expect(picker).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
  const today = (await picker.boundingBox())!.width;
  await picker.click();
  const menu = page.getByRole('listbox', { name: '统计范围' });
  await expect(menu).toBeVisible();
  // Under its button, never over it; the current range checked.
  expect((await menu.boundingBox())!.y).toBeGreaterThan((await picker.boundingBox())!.y + 20);
  await expect(page.getByRole('option', { name: '今天' })).toHaveAttribute('aria-selected', 'true');
  // Arrow keys and Return pick; Esc and a click elsewhere close without picking.
  await page.keyboard.press('Escape');
  await expect(menu).toHaveCount(0);
  await picker.click();
  await page.mouse.click(5, 600);
  await expect(menu).toHaveCount(0);
  await choose(page, /统计范围/, '近 24 小时');
  await expect(page.locator('.picker .current')).toHaveText('近 24 小时');
  expect((await picker.boundingBox())!.width).toBeGreaterThan(today + 20);
});

test('the range menu opens without moving the page, and fits a small pinned panel', async ({ page }) => {
  await open(page);
  await button(page, '钉住面板').click();
  // The panel made small at its corner.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-resized', { detail: { width: 360, height: 260 } })));
  await expect.poll(async () => (await page.locator('.window').boundingBox())!.height).toBeLessThan(300);
  const viewport = page.locator('.dashboard').locator('xpath=ancestor::div[contains(@class,"viewport")]').first();
  const before = await viewport.evaluate((node) => node.scrollTop);
  const heading = (await page.locator('.picker .trigger').boundingBox())!.y;
  await page.locator('.picker .trigger').click();
  const menu = page.getByRole('listbox', { name: '统计范围' });
  await expect(menu).toBeVisible();
  await page.waitForTimeout(250);
  // Nothing under the pointer moves, and the list scrolls inside a menu that ends inside the window.
  expect(await viewport.evaluate((node) => node.scrollTop)).toBe(before);
  expect((await page.locator('.picker .trigger').boundingBox())!.y).toBe(heading);
  const box = (await menu.boundingBox())!, window = (await page.locator('.window').boundingBox())!;
  expect(box.y + box.height).toBeLessThanOrEqual(window.y + window.height);
  // End goes to the list's last range and leaves the page where it is; the arrows walk the list round.
  await page.keyboard.press('End');
  await expect(page.getByRole('option', { name: '全部' })).toBeInViewport();
  expect(await viewport.evaluate((node) => node.scrollTop)).toBe(before);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Enter');
  await expect(page.locator('.picker .current')).toHaveText('全部');
});

test('a module\'s checkbox in the grid is a control of its own: Space switches it, Return on the cell opens the settings (GRID-1)', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  const box = page.getByRole('checkbox', { name: '在主页显示 Claude', exact: true });
  const cell = page.locator('.modules').getByRole('button', { name: 'Claude', exact: true });
  const heading = page.getByRole('heading', { level: 2, name: 'Claude', exact: true });
  await expect(box).toHaveAttribute('aria-checked', 'true');
  // Two controls in the cell's order on screen, both in the keyboard's way: the checkbox, then the cell. (Tab itself
  // goes by the system's keyboard navigation setting; the test's WebKit tabs through form fields only.)
  expect(await cell.locator('xpath=..').evaluate((slot) =>
    [...slot.querySelectorAll('button')].map((b) => `${b.getAttribute('aria-label')}:${b.tabIndex}`))).toEqual(['在主页显示 Claude:0', 'Claude:0']);
  // The keyboard: the checkbox takes the focus, Space switches it and leaves the focus there; Return on the cell opens
  // Claude's settings.
  await box.focus();
  await page.keyboard.press('Space');
  await expect(box).toHaveAttribute('aria-checked', 'false');
  await expect(box).toBeFocused();
  await page.keyboard.press('Space');
  await expect(box).toHaveAttribute('aria-checked', 'true');
  await cell.focus();
  await page.keyboard.press('Enter');
  await expect(heading).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.modules')).toBeVisible();
  // The mouse keeps both ways in: the box's spot switches, the name opens.
  await box.click();
  await expect(box).toHaveAttribute('aria-checked', 'false');
  await expect(page.locator('.modules')).toBeVisible();
  await cell.locator('.name').click();
  await expect(heading).toBeVisible();
  await page.keyboard.press('Escape');
  await box.click();
  await expect(box).toHaveAttribute('aria-checked', 'true');
  // A module with nothing to set stays one switch, the whole cell.
  const summary = page.locator('.modules').getByRole('button', { name: 'Summary', exact: true });
  const was = await summary.getByRole('checkbox').getAttribute('aria-checked');
  await summary.locator('.name').click();
  await expect(summary.getByRole('checkbox')).toHaveAttribute('aria-checked', was === 'true' ? 'false' : 'true');
  await summary.locator('.name').click();
  await expect(summary.getByRole('checkbox')).toHaveAttribute('aria-checked', was!);
});

test('in the module grid a checkbox, an icon and a name sit on one line, in the columns of the header', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  const cell = page.getByRole('button', { name: 'Claude', exact: true });
  const toggle = page.getByRole('checkbox', { name: '在主页显示 Claude', exact: true });
  const box = (await cell.boundingBox())!, check = (await toggle.locator('.box').boundingBox())!, name = (await cell.locator('.name').boundingBox())!;
  expect(Math.abs(check.y + check.height / 2 - (box.y + box.height / 2))).toBeLessThanOrEqual(0.5);
  expect(Math.abs(name.y + name.height / 2 - (box.y + box.height / 2))).toBeLessThanOrEqual(1);
  // A setting has no checkbox: its icon sits in the checkboxes' column and its name in the modules' icon column, the
  // title's (measured once the page has slid in).
  const setting = page.getByRole('button', { name: '外观', exact: true }), module = page.getByRole('button', { name: 'Summary', exact: true });
  const summaryBox = page.getByRole('checkbox', { name: '在主页显示 Summary', exact: true });
  await expect(async () => {
    const icon = (await setting.locator(':scope > .icon').boundingBox())!, box = (await summaryBox.boundingBox())!;
    expect(Math.abs(icon.x + icon.width / 2 - (box.x + box.width / 2))).toBeLessThanOrEqual(1);
    expect(Math.abs((await setting.locator('.name').boundingBox())!.x - (await module.locator(':scope > .icon').boundingBox())!.x)).toBeLessThanOrEqual(0.5);
    expect(Math.abs((await setting.locator('.name').boundingBox())!.x - (await page.locator('.modules .heading').boundingBox())!.x)).toBeLessThanOrEqual(0.5);
  }).toPass();
});

test('pinned, a press on the grabber or just around it moves the window on every page, scrolled or not (PIN-1)', async ({ page }) => {
  await open(page);
  await button(page, '钉住面板').click();
  const grabber = page.locator('.grabber');
  await expect(grabber).toBeVisible();
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const w = window as unknown as { drags: number };
    w.drags = 0;
    shell.drag = () => { w.drags++; return Promise.resolve(); };
  }, panelShell);
  const drags = () => page.evaluate(() => (window as unknown as { drags: number }).drags);
  const frame = (await page.locator('.window').boundingBox())!;
  let count = 0;
  const moves = async (x: number, y: number) => {
    await page.mouse.move(frame.x + x, frame.y + y);
    await page.mouse.down();
    await page.mouse.up();
    expect(await drags(), `a press ${y}pt down, ${x}pt in`).toBe(++count);
  };
  // On the grabber (4 to 8pt down), above and below it, at its ends and out at the sides; below, the header's strip.
  for (const y of [1, 4, 6, 8, 10]) for (const x of [12, 165, 180, 195, 348]) await moves(x, y);
  // The header's strip beside Starmeter, past the update mark (a button of its own, opening the updates).
  const mark = await page.locator('.update-mark').boundingBox();
  const strip = mark ? Math.round(mark.x - frame.x + mark.width + 8) : 150;
  await moves(strip, 24);
  // The header's buttons start below it and keep their whole place.
  for (const control of [button(page, '取消钉住面板'), button(page, '主页模块与设置'), button(page, '分享用量图'), page.getByRole('button', { name: /统计范围/ }).first()]) {
    const box = (await control.boundingBox())!;
    expect(await control.evaluate((element, [x, y]) => document.elementFromPoint(x, y)?.closest('button') === element, [box.x + box.width / 2, box.y + 0.5])).toBe(true);
  }
  // A press after one whose release the window drag kept comes without a pointerdown: it still moves the window.
  await page.mouse.move(frame.x + 180, frame.y + 6);
  await page.mouse.down();
  await page.mouse.down();
  await page.mouse.up();
  expect(await drags()).toBe(count += 2);
  await page.mouse.move(frame.x + strip, frame.y + 24);
  await page.mouse.down();
  await page.mouse.down();
  await page.mouse.up();
  expect(await drags()).toBe(count += 2);
  // The homepage scrolled: its header has gone up, and the grabber's place still moves the window.
  const viewport = page.locator('.home .viewport');
  await page.mouse.move(frame.x + 180, frame.y + 300);
  await page.mouse.wheel(0, 110);
  await expect.poll(() => viewport.evaluate((element) => element.scrollTop)).toBeGreaterThan(100);
  await moves(180, 6);
  await moves(60, 10);
  // Faded once the pointer rests, it moves the window all the same.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-hover', { detail: false })));
  await expect(grabber).toHaveClass(/faded/);
  await moves(180, 6);
  // The share page, by the grabber and by its own strip.
  await button(page, '分享用量图').click();
  await expect(page.locator('.share-page, .share').first()).toBeVisible();
  await moves(180, 6);
  await moves(348, 30);
  await page.keyboard.press('Escape');
  // Unpinned, the top is the page's again and nothing moves the window.
  await button(page, '取消钉住面板').click();
  await expect(page.locator('.strip')).toHaveCount(0);
  await page.mouse.move(frame.x + 180, frame.y + 6);
  await page.mouse.down();
  await page.mouse.up();
  expect(await drags()).toBe(count);
});

test('网络访问: a status answer from before 停止 and 重新开始 leaves the new address alone (PHONE-5)', async ({ page }) => {
  await open(page);
  // Each start a new port; the status asked every ten seconds is held back, and answers with the first address.
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    const w = window as unknown as { port: number; answer: () => void };
    const view = (port: number) => ({ local: `http://192.168.1.20:${port}/#k=0123456789abcdef0123456789abcdef`, public: null, secondsLeft: 0 });
    w.port = 49000;
    shell.phoneStart = () => Promise.resolve(view(++w.port));
    shell.phoneStatus = () => { const first = view(49001); return new Promise((resolve) => (w.answer = () => resolve(first))); };
  }, panelShell);
  // The page's ten seconds on a clock the test moves (installed now: the module lookup above reads real timings).
  await page.clock.install();
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:49001/');
  // The status is asked, and still out when 停止 and 重新开始 bring a new address.
  await page.clock.fastForward(10_500);
  await expect.poll(() => page.evaluate(() => typeof (window as unknown as { answer?: () => void }).answer)).toBe('function');
  await button(page, '停止').click();
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:49002/');
  await page.evaluate(() => (window as unknown as { answer: () => void }).answer());
  await page.waitForTimeout(200);
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:49002/');
  await expect(phone.locator('svg.qr')).toBeVisible();
});

test('手绘 lays its paper on the computer\'s background: opaque for 实色, cold-pressed and translucent for 磨砂, tracing paper for 玻璃', async ({ page }) => {
  await open(page);
  await button(page, '主页模块与设置').click();
  await button(page, '外观').click();
  await page.getByRole('radio', { name: '手绘' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-style', 'sketch');
  const paper = () => page.locator('.window').evaluate((w) => {
    const css = getComputedStyle(w), seen = css.backgroundColor.match(/\/\s*([\d.]+)\)|rgba\([^)]*,\s*([\d.]+)\)/);
    return { material: w.dataset.material, alpha: seen ? Number(seen[1] ?? seen[2]) : 1, image: css.backgroundImage };
  });
  // 实色: the drawing paper, opaque and finely dotted.
  let shown = await paper();
  expect(shown.material).toBe('solid');
  expect(shown.alpha).toBe(1);
  // 磨砂: heavy cold-pressed paper, its clouds (the turbulence at 0.016) and tooth, the desktop's frost faintly through.
  await page.getByRole('radio', { name: '磨砂' }).click();
  await expect.poll(async () => (await paper()).material).toBe('frosted');
  shown = await paper();
  expect(shown.alpha).toBeGreaterThan(0.75);
  expect(shown.alpha).toBeLessThan(0.9);
  expect(shown.image).toContain('0.016');
  // 玻璃: tracing paper, plainly translucent, its fibres (0.035 0.5) and a sheen across it.
  await page.getByRole('radio', { name: '玻璃' }).click();
  await expect.poll(async () => (await paper()).material).toBe('glass');
  shown = await paper();
  expect(shown.alpha).toBeGreaterThan(0.45);
  expect(shown.alpha).toBeLessThan(0.65);
  expect(shown.image).toContain('0.035');
  expect(shown.image).toContain('linear-gradient');
  // Back to 实色: opaque again.
  await page.getByRole('radio', { name: '实色' }).click();
  await expect.poll(async () => (await paper()).alpha).toBe(1);
});

test('外观 → 风格 draws the panel by hand, in faces scaled to the usual width, kept across a reload, and back', async ({ page }) => {
  await open(page);
  const standard = await page.locator('.window').boundingBox();
  await button(page, '主页模块与设置').click();
  await button(page, '外观').click();
  await expect(page.getByRole('radio', { name: '标准' })).toHaveAttribute('aria-checked', 'true');
  await page.getByRole('radio', { name: '手绘' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-style', 'sketch');
  await expect(page.getByRole('radio', { name: '手绘' })).toHaveAttribute('aria-checked', 'true');
  // The hand's letters, scaled to the system faces' width: a line keeps its length.
  const widths = await page.evaluate(async () => {
    await document.fonts.load('13px "Starmeter Hand"', 'A');
    const width = (family: string) => {
      const span = Object.assign(document.createElement('span'), { textContent: 'ChatGPT 14.46M Token · 45 requests' });
      Object.assign(span.style, { position: 'absolute', fontSize: '13px', fontFamily: family, whiteSpace: 'nowrap' });
      document.body.append(span);
      const measured = span.getBoundingClientRect().width;
      span.remove();
      return measured;
    };
    return { hand: width('"Starmeter Hand"'), chalkboard: width('"Chalkboard SE"') };
  });
  // Chalkboard SE at 97%, no wider than San Francisco (this test's WebKit has no San Francisco to compare with).
  expect(widths.hand / widths.chalkboard).toBeCloseTo(0.97, 2);
  expect(await page.locator('.window').evaluate((e) => getComputedStyle(e).fontFamily)).toContain('Starmeter Hand');
  // Chinese in 霞鹜文楷, bundled with the app and loaded from its own files; only Chinese: letters stay in Chalkboard.
  expect(await page.locator('.window').evaluate((e) => getComputedStyle(e).fontFamily)).toContain('Starmeter Kai');
  expect(await page.evaluate(async () => (await document.fonts.load('16px "Starmeter Kai"', '用量')).length)).toBeGreaterThan(0);
  expect(await page.evaluate(async () => (await document.fonts.load('16px "Starmeter Kai"', 'Magpie')).length)).toBe(0);
  // Coloured strokes, as the 手绘 picture draws: a wavy line under the name, each tool's models hatched in its pen.
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(page.locator('.card .fill').first()).toBeVisible();
  await expect(page.locator('h1.heading')).toHaveCSS('text-decoration-style', 'wavy');
  const bar = page.locator('.card .fill').first();
  expect(await bar.evaluate((e) => getComputedStyle(e).backgroundImage)).toContain('repeating-linear-gradient');
  expect(await page.locator('.card').first().evaluate((e) => getComputedStyle(e).getPropertyValue('--pen'))).toMatch(/^#/);
  // The three figures each in its own pen, and no box round them.
  const figurePens = await page.locator('.summary .figure.num').evaluateAll((all) => all.map((e) => getComputedStyle(e).color));
  expect(new Set(figurePens).size).toBe(3);
  // The picture's own strokes: each tool's mark ringed by hand, the trend on sketched axes with a ring round its latest
  // reading in place of the grid and the dot.
  await expect(page.locator('.card svg.ring path').first()).toHaveAttribute('stroke', /^#/);
  await expect(page.locator('svg.chart > line')).toHaveCount(0);
  await expect(page.locator('svg.chart circle')).toHaveCount(0);
  // Chalkboard's line box is taller than a row's: a name clips only across, so the tail of its g is never cut off.
  expect(await page.locator('.card .name').first().evaluate((e) => [getComputedStyle(e).overflowX, getComputedStyle(e).overflowY])).toEqual(['clip', 'visible']);
  // Kept: the homepage drawn by hand after a reload, laid out as before.
  await page.reload();
  await expect(page.locator('.dashboard')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-style', 'sketch');
  expect((await page.locator('.window').boundingBox())!.width).toBe(standard!.width);
  // And back to the standard look.
  await button(page, '主页模块与设置').click();
  await button(page, '外观').click();
  await page.getByRole('radio', { name: '标准' }).click();
  await expect(page.locator('html')).not.toHaveAttribute('data-style', 'sketch');
});

test('the page carries no inline style: in the app, under its CSP, nothing stands over the panel', async ({ page }) => {
  // Tauri puts a nonce on every inline <style> of index.html and into style-src, which turns 'unsafe-inline' off: each
  // style attribute is then refused. The hand's filter, kept out of the flow by one, stood as a 16-point line over the
  // panel: a gap under the menu bar, the panel's foot cut off (the user: 为什么状态栏图标离页面这么远).
  const html = readFileSync(new URL('../ui/index.html', import.meta.url), 'utf8');
  const markup = html.replace(/<!--[\s\S]*?-->/g, '');
  expect(markup).not.toMatch(/<style[\s>]/i);
  expect(markup).not.toMatch(/\sstyle\s*=/i);
  // And under such a policy (a nonce, no 'unsafe-inline', as the app has whenever a <style> is there), the page's first
  // rules still hold: nothing above the panel.
  await page.route((url) => url.pathname === '/', (route) => route.fulfill({
    status: 200,
    headers: { 'Content-Type': 'text/html', 'Content-Security-Policy': "default-src 'self'; style-src 'self' 'nonce-1234'" },
    body: html.replace(/<script type="module"[^>]*><\/script>/, ''),
  }));
  await page.goto('/');
  // (The app's own styles aren't loaded here: the body keeps its 8 pixels; what counts is nothing between it and #app.)
  expect(await page.evaluate(() => ({
    above: document.getElementById('app')!.getBoundingClientRect().top - document.body.getBoundingClientRect().top,
    filters: getComputedStyle(document.querySelector('svg.filters')!).position,
  }))).toEqual({ above: 0, filters: 'absolute' });
});

test('folded plans match the most used account and keep marks with long amounts', async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const snapshot = backend.snapshot;
    backend.snapshot = async () => {
      const shot = await snapshot();
      for (const row of shot.entries) {
        if (row.module === 'chatgpt') Object.assign(row, { value: '已用 main 12% · alt 96.5%', usageLevel: 'critical', gauges: [], share: undefined });
        if (row.module === 'claude-subscription') Object.assign(row, { value: '额外用量剩 $150.10', share: 1 });
        if (row.module === 'cursor-subscription') Object.assign(row, { value: '余 123,456 Credits', share: 1 });
        if (row.module === 'deepseek') row.value = '余额 ¥9,789,934.51 · $321,072.75';
        if (row.module === 'claude-api') row.value = '本月已用 $153,839.99';
      }
      return shot;
    };
  });
  await page.getByRole('radio', { name: '模型' }).click();
  await expect(page.locator('[data-module="chatgpt"]')).toContainText('96.5%');
  const plans = page.locator('[data-section="home-plans"]');
  await plans.click();
  await page.locator('[data-section="home-apis"]').click();
  await expect(plans.locator('.num').first()).toHaveText('96.5%');
  await expect(plans.locator('.fold-icon')).toHaveCount(4);
  for (const line of await page.locator('.fold-summary').all()) {
    expect(await line.evaluate(el => el.scrollWidth <= el.clientWidth && [...el.querySelectorAll('.num, .fold-icon')].every(n => {
      const item = n.getBoundingClientRect(), box = el.getBoundingClientRect();
      return item.left >= box.left - 1 && item.right <= box.right + 1 && item.bottom <= box.bottom + 1;
    }))).toBe(true);
  }
});

test('FOLD-1: 订阅, API and 服务 fold independently with persistent state, and 允许折叠 folds/unfolds all three', async ({ page }) => {
  await open(page);
  // All three sections start expanded on a fresh panel, each with its own fold toggle.
  const plans = page.locator('.rows-fold[data-section="home-plans"]');
  const apis = page.locator('.rows-fold[data-section="home-apis"]');
  const services = page.locator('.rows-fold[data-section="home-services"]');
  await expect(plans).toHaveAttribute('aria-expanded', 'true');
  await expect(apis).toHaveAttribute('aria-expanded', 'true');
  await expect(services).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.row', { hasText: 'Kimi API' })).toBeVisible();

  // Fold API alone: subscriptions and services stay open, API shows compact preview, and the choice survives reload.
  await apis.click();
  await expect(apis).toHaveAttribute('aria-expanded', 'false');
  await expect(apis.locator('.fold-preview')).toBeVisible();
  // Folded, each API is its mark and its figure, its name said on hover; no dots between them.
  await expect(apis.locator('.fold-icon')).toHaveCount(3);
  await expect(apis.locator('.fold-icon').nth(2)).toHaveAttribute('title', 'DeepSeek');
  await expect(apis.locator('.fold-summary')).toHaveText(/\$12\.40\s*¥229\.15$/);
  await expect(apis.locator('.fold-dot')).toHaveCount(0);
  await expect(plans).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.row', { hasText: 'Kimi API' })).toHaveCount(0);
  await expect(page.locator('.row', { hasText: 'ChatGPT 订阅' })).toBeVisible();
  await page.reload();
  await expect(page.locator('.rows-fold[data-section="home-apis"]')).toHaveAttribute('aria-expanded', 'false');
  await expect(page.locator('.rows-fold[data-section="home-plans"]')).toHaveAttribute('aria-expanded', 'true');

  // The plans fold to their marks and shares, four of them, each mark on the line of its figure.
  await page.locator('.rows-fold[data-section="home-plans"]').click();
  const planLine = page.locator('.rows-fold[data-section="home-plans"] .fold-summary');
  await expect(planLine).toHaveText(/^\s*38%\s*76%\s*91%\s*9%\s*$/);
  const middles = await planLine.evaluate((line) => [...line.querySelectorAll('.fold-icon, .num')].map((el) => {
    const r = el.getBoundingClientRect();
    return r.top + r.height / 2;
  }));
  expect(Math.max(...middles) - Math.min(...middles)).toBeLessThan(1.5);
  expect(await planLine.evaluate((line) => line.scrollWidth <= line.clientWidth)).toBe(true);
  await page.locator('.rows-fold[data-section="home-plans"]').click();

  // Enabling 允许折叠 in 外观 folds all three sections at once; each can still be unfolded individually.
  await button(page, '主页模块与设置').click();
  await page.getByText('外观', { exact: true }).click();
  await page.getByRole('switch', { name: /^允许折叠/ }).click();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(plans).toHaveAttribute('aria-expanded', 'false');
  await expect(plans.locator('.fold-icon[title="ChatGPT"]')).toHaveCount(1);
  await expect(apis).toHaveAttribute('aria-expanded', 'false');
  await expect(services).toHaveAttribute('aria-expanded', 'false');
  await apis.click();
  await expect(apis).toHaveAttribute('aria-expanded', 'true');
  await expect(page.locator('.row', { hasText: 'Kimi API' })).toBeVisible();
  await expect(plans).toHaveAttribute('aria-expanded', 'false');
});

test('PERF-10: LiveFeed.smoothRates reacts immediately on landing, holds smoothly over 5s, and glides down cleanly', async ({ page }) => {
  await open(page);
  const result = await page.evaluate(async () => {
    const { LiveFeed } = await import('/src/lib/live.ts');
    const feed = new LiveFeed();
    const base = {
      rangeKey: 'today', rangeLabel: '今天', chartUnit: '小时', chartSpan: '00:00–10:00',
      providers: [{ id: 'codex', name: 'ChatGPT', available: true, tokens: 1000, output: 1000, requests: 1, cost: 0.01, unpriced: 0, cache: null, models: [], history: [] }],
      dates: ['09:00', '10:00'],
    };
    const t0 = 1_700_000_000_000;
    // Steady baseline for 60s, then a sudden 1,100-token output burst lands at t0 + 60_000 (= 200 Token/s over 5.5s hold).
    for (let s = 0; s < 60; s += 2) feed.add(base as never, t0 + s * 1000);
    const burst = { ...base, providers: [{ ...base.providers[0], tokens: 2100, output: 2100, requests: 2 }] };
    feed.add(burst as never, t0 + 60_000);
    // Right at landing (t = t0 + 60_000): leading edge jumps immediately (>= 60% of raw peak).
    const timesAtLand = Array.from({ length: 61 }, (_, i) => t0 + i * 1000);
    const smoothedAtLand = feed.smoothRates(timesAtLand);
    const atLand = smoothedAtLand.at(-1)!;
    // Headline rate holds steady across the 5.5s hold (t + 350ms, t + 5s) and drops to 0 by +6s.
    const headlineAt350 = feed.rate(t0 + 60_350)!;
    const headlineAt5s = feed.rate(t0 + 65_000)!;
    const headlineAt6s = feed.rate(t0 + 66_000)!;
    feed.add(burst as never, t0 + 62_000);
    const times = Array.from({ length: 81 }, (_, i) => t0 + i * 1000);
    const smoothed = feed.smoothRates(times);
    const raw60 = feed.rateSeries([t0 + 60_000])[0] ?? 0;
    const at1s = smoothed[61];
    const at3s = smoothed[63];
    const at9s = smoothed[69];
    const at11s = smoothed[71];
    const at20s = smoothed[80];
    const solo = feed.rate(t0 + 80_000)!;
    // Fractional tail smoothness check on the release glide after +5.5s (t0 + 66_000..69_000).
    const tailTimes = [t0 + 66_000, t0 + 67_000, t0 + 68_000, t0 + 68_120, t0 + 69_000];
    const tail = feed.smoothRates(tailTimes);
    const prevSlope = Math.abs(tail[2] - tail[1]);
    const fracSlope = Math.abs((tail[3] - tail[2]) / 0.12);
    const nextSlope = Math.abs((tail[4] - tail[3]) / 0.88);
    return { raw60, atLand, headlineAt350, headlineAt5s, headlineAt6s, at1s, at3s, at9s, at11s, at20s, solo, minVal: Math.min(...smoothed), prevSlope, fracSlope, nextSlope };
  });
  expect(result.raw60).toBeCloseTo(200, 1);
  // Immediate onset: >= 60% of raw peak visible at landing (t=0), full plateau across +1s..+3s.
  expect(result.atLand / result.raw60).toBeGreaterThanOrEqual(0.6);
  expect(result.at1s / result.raw60).toBeGreaterThanOrEqual(0.9);
  expect(result.at3s / result.raw60).toBeGreaterThanOrEqual(0.95);
  // Headline rate stays rock steady across the 5.5s hold and drops to 0 by +6s.
  expect(result.headlineAt350).toBeCloseTo(200, 1);
  expect(result.headlineAt5s).toBeCloseTo(200, 1);
  expect(result.headlineAt6s).toBe(0);
  // Smooth release glide after the hold: down below 40 by +9s and near 0 by +11s.
  expect(result.at9s).toBeLessThan(40);
  expect(result.at11s).toBeLessThan(10);
  expect(result.at20s).toBe(0);
  expect(result.solo).toBe(0);
  expect(result.minVal).toBeGreaterThanOrEqual(0);
  // Smooth release without shelf/cliff kink across fractional timestamps.
  expect(result.fracSlope).toBeLessThan(result.prevSlope * 1.05);
});

test('closing the panel from 模型/项目/会话 resets to 工具 while hidden so reopening never visibly jumps', async ({ page }) => {
  await open(page);
  const tab = (name: string) => page.getByRole('radiogroup', { name: '卡片分组' }).getByRole('radio', { name, exact: true });
  await tab('模型').click();
  await expect(tab('模型')).toHaveAttribute('aria-checked', 'true');
  // Closing the panel immediately resets back to 工具 while hidden (before panel-opened even arrives).
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-closed')));
  await expect(tab('工具')).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.list .card .name').first()).toHaveText('Claude');
  // Reopening finds 工具 already painted on the first frame.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('panel-opened', { detail: { modules: false, maxHeight: 900 } })));
  await expect(tab('工具')).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.list .card .name').first()).toHaveText('Claude');
});

test('a running tool keeps its live line continuous along 0 to 现在 instead of breaking off mid-chart', async ({ page }) => {
  await open(page);
  const result = await page.evaluate(async () => {
    const { drawLines } = await import('/src/lib/liveLines.ts');
    const canvas = document.createElement('canvas');
    canvas.width = 300;
    canvas.height = 100;
    const ctx = canvas.getContext('2d')!;
    const points = (ys: number[]) => ys.map((y, i): [number, number] => [i * 50, y]);
    const base = 90;
    const total = points([40, 50, 60, 50, 60, 60]);
    const gemini = points([50, 55, 60, 50, 60, 60]);
    // Claude was active on the left, then rested at 0 (y = base) on the right while still running.
    const claude = points([80, 85, 90, 90, 90, 90]);
    const drawnRunning = drawLines(ctx, {
      total, base, plotTop: 10, totalColour: '#00ffaa', areaColour: '#00ffaa', dark: true,
      tools: [
        { id: 'gemini', points: gemini, colour: '#00aaff', running: true },
        { id: 'claude', points: claude, colour: '#ff8800', running: true },
      ],
    });
    // Continuous running line is clearly visible along 0 (1.2px stroke splits across y=89..90); stopped tool fades back.
    const bandAlpha = () => Math.max(ctx.getImageData(225, base - 1, 1, 1).data[3], ctx.getImageData(225, base, 1, 1).data[3]);
    const runningAlpha = bandAlpha();
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    const drawnStopped = drawLines(ctx, {
      total, base, plotTop: 10, totalColour: '#00ffaa', areaColour: '#00ffaa', dark: true,
      tools: [
        { id: 'gemini', points: gemini, colour: '#00aaff', running: true },
        { id: 'claude', points: claude, colour: '#ff8800', running: false },
      ],
    });
    const stoppedAlpha = bandAlpha();
    return {
      runningDots: drawnRunning.dots,
      stoppedDots: drawnStopped.dots,
      runningAlpha,
      stoppedAlpha,
    };
  });
  expect(result.runningDots).toContain('claude');
  expect(result.stoppedDots).not.toContain('claude');
  expect(result.runningAlpha).toBeGreaterThan(90);
  expect(result.stoppedAlpha).toBeLessThan(40);
  expect(result.runningAlpha).toBeGreaterThan(result.stoppedAlpha * 4);
});

test('网络访问: 自有域名 is a row of the same network\'s settings, no switch: set, its code beside the network\'s with the same key, checked; cleared, gone; kept', async ({ page }) => {
  // 用户：去掉开关，改成域名一行。
  await open(page);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  const domain = phone.getByRole('textbox', { name: '域名/IP' });
  const apply = phone.locator('.setup').getByRole('button', { name: '应用' });
  await expect(phone.getByRole('switch')).toHaveCount(0);
  // Off: the row there, empty, with its hint; nothing to apply. No 转发到 row (用户：转发到这一行有必要吗？): the network's
  // address under its code is where a proxy forwards to.
  await expect(domain).toHaveValue('');
  await expect(domain).toHaveAttribute('placeholder', 'http(s)://starmeter.example.com（可不填）');
  await expect(apply).toHaveCount(0);
  // Not a domain or IP: nothing said while it is typed; on 应用, said, and nothing saved (用户：域名/IP 点击了应用之后再
  // 检查格式等，不行就不能应用).
  await domain.fill('meter.example.com/x');
  await expect(phone.locator('.failed')).toHaveCount(0);
  await apply.click();
  await expect(phone.locator('.failed')).toHaveText('格式不对：填域名或 IP，比如 starmeter.example.com');
  await expect(apply).toBeVisible();
  // Nor a name a web address parser lets through (用户：这还生成二维码？ip/域名格式不对，就不生成二维码，先检查格式啊).
  for (const typed of ['2.2..', 'https://2.2..', '2.2', 'nas']) {
    await domain.fill(typed);
    await apply.click();
    await expect(phone.locator('.failed')).toHaveText('格式不对：填域名或 IP，比如 starmeter.example.com');
  }
  // 开始 with it so: nothing started, no code for it.
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  // Typed again: what was said goes. An IP is http unless https is typed.
  await domain.fill('203.0.113.7:8443');
  await expect(phone.locator('.failed')).toHaveCount(0);
  await apply.click();
  await button(page, '开始').click();
  await expect(phone.locator('.card .copy-link').nth(1)).toHaveAttribute('title', /^http:\/\/203\.0\.113\.7:8443\/#k=/);
  // The field says it as saved, its http:// kept.
  await expect(domain).toHaveValue('http://203.0.113.7:8443');
  await button(page, '停止').click();
  // Typed: 应用; applied, kept, nothing started.
  await domain.fill('Meter.Example.com');
  await apply.click();
  await expect(apply).toHaveCount(0);
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  // 开始: the network's code and the domain's side by side, one key; the domain checked.
  await button(page, '开始').click();
  await expect(phone.locator('.card-title')).toHaveText(['局域网', '反代']);
  const links = await phone.locator('.card .copy-link').evaluateAll((list) => list.map((element) => element.getAttribute('title') ?? ''));
  const key = (link: string) => link.match(/#k=([0-9a-f]+)/)?.[1];
  expect(links[1]).toMatch(/^https:\/\/meter\.example\.com\/#k=/);
  expect(key(links[1])).toBe(key(links[0]));
  await expect(phone.locator('.check.ok')).toContainText('已确认能通过 meter.example.com 打开');
  // Cleared and Return while on: the network's code alone, nothing stopped.
  await domain.fill('');
  await domain.press('Enter');
  await expect(phone.locator('.card')).toHaveCount(0);
  await expect(phone.locator('svg.qr')).toHaveCount(1);
  // Typed and 开始 at once, no 应用 first: saved as it starts.
  await button(page, '停止').click();
  await domain.fill('meter.example.com');
  await button(page, '开始').click();
  await expect(phone.locator('.card-title')).toHaveText(['局域网', '反代']);
  // 停止: no codes; the domain stays, there too when the page is opened again.
  await button(page, '停止').click();
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(domain).toHaveValue('https://meter.example.com');
  await page.keyboard.press('Escape');
  await expect(phone).toHaveCount(0);
  await button(page, '网络访问').click();
  await expect(domain).toHaveValue('https://meter.example.com');
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
});

test('网络访问: your own domain says why it didn\'t start or doesn\'t open, and checks again', async ({ page }) => {
  const start = async (query: string, typed: string) => {
    await open(page, query);
    await button(page, '网络访问').click();
    await page.getByRole('textbox', { name: '域名/IP' }).fill(typed);
    await button(page, '开始').click();
  };
  const phone = page.locator('.phone-page');
  const answerCheck = () => page.evaluate(() => (window as unknown as { answerCheck: () => void }).answerCheck());
  // The port taken by another app (a domain set holds it, its proxy forwarding there): said under the settings, nothing
  // started, the port's field open to pick another there.
  await start('?port-taken', 'meter.example.com');
  await expect(phone.locator('.failed')).toHaveText('端口 51234 被别的程序占用');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(page.getByRole('radio', { name: '同一网络 / 反代' }).locator('.on')).toHaveCount(0);
  await expect(phone.getByRole('textbox', { name: '端口' })).toBeFocused();
  await expect(button(page, '开始')).toBeVisible();
  // The proxy answering with its own page: on, with what to look at, and 再检查 (the check held until answered, so
  // its wait is seen whatever the machine's pace).
  await start('?domain-502&check-held', 'meter.example.com');
  await expect(phone.locator('.check')).toHaveText('正在确认手机能打开…');
  await answerCheck();
  const caution = phone.locator('.check.caution');
  await expect(caution).toContainText('meter.example.com 有回应（HTTP 502），但不是 Starmeter：检查反代是否转发到 192.168.1.20:51234');
  await caution.getByRole('button', { name: '再检查' }).click();
  await expect(phone.locator('.check')).toHaveText('正在确认手机能打开…');
  await answerCheck();
  await expect(caution).toBeVisible();
  await button(page, '停止').click();
  // Nothing answering: why, in words to act on, as a caution (a phone outside may still get through).
  await start('?domain-unreachable', 'meter.example.com');
  await expect(caution).toContainText('这台电脑没能打开 meter.example.com（找不到这个域名）');
  await button(page, '停止').click();
  // The asking itself failing: said so, with 再检查, not left blank.
  await start('?check-fails', 'meter.example.com');
  await expect(caution).toContainText('没能检查 meter.example.com 能不能打开');
  await expect(caution.getByRole('button', { name: '再检查' })).toBeVisible();
  await button(page, '停止').click();
  // Not a domain or IP: said on 开始, which starts nothing.
  await start('', 'meter.example.com/x');
  await expect(phone.locator('.failed')).toHaveText('格式不对：填域名或 IP，比如 starmeter.example.com');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  // An http address sent on to https: to give it as https.
  await start('?domain-redirect', 'http://home.lan:8080');
  await expect(caution).toContainText('总是跳到 https 时，把域名改成 https://home.lan');
  await expect(caution).not.toContainText('https://home.lan:8080');
  await page.evaluate(() => localStorage.removeItem('starmeter.test-phone'));
});

test('网络访问: 同一网络 takes a port of its own under 换端口, held from then on; a port taken or not one to give is said under its field; emptied, the app picks again', async ({ page }) => {
  // 用户：同一网络也支持指定端口号吧。
  await open(page);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  const now = phone.locator('.setup .row').first().locator('.row-value');
  // Off: the port as it is, and 换端口.
  await expect(now).toHaveText('51234');
  await expect(phone.getByRole('textbox', { name: '端口' })).toHaveCount(0);
  await phone.getByRole('button', { name: '换端口' }).click();
  const port = phone.getByRole('textbox', { name: '端口' });
  await expect(port).toBeFocused();
  await expect(port).toHaveValue('51234');
  // Not a port one can give: said under the field, nothing started.
  await port.fill('80');
  await port.press('Enter');
  await expect(phone.locator('.failed')).toHaveText('端口填 1024 到 65535 之间的数');
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  // A port of its own: the code at it, and kept (the page opened again says it, off or on).
  await port.fill('8080');
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:8080/');
  await expect(phone.locator('.failed')).toHaveCount(0);
  // On, 换端口 then 应用 on the port it is on (untouched, or typed again): the field closes, nothing moves (用户：换端口，
  // 如果相同端口，应用按钮点不动).
  for (const typed of [null, '8080']) {
    await phone.getByRole('button', { name: '换端口' }).click();
    if (typed) await phone.getByRole('textbox', { name: '端口' }).fill(typed);
    await phone.locator('.setup').getByRole('button', { name: '应用' }).click();
    await expect(phone.getByRole('textbox', { name: '端口' })).toHaveCount(0);
    await expect(now).toHaveText('8080');
    await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:8080/');
  }
  await button(page, '停止').click();
  await expect(now).toHaveText('8080');
  await open(page);
  await button(page, '网络访问').click();
  await expect(now).toHaveText('8080');
  // Emptied: the app's own pick again, the port as it stands; started with it.
  await phone.getByRole('button', { name: '换端口' }).click();
  await expect(port).toHaveAttribute('placeholder', '自动');
  await port.fill('');
  await port.press('Enter');
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:8080/');
  await button(page, '停止').click();
  // Another app's port: said under the field, open to pick another, 开始 still there (not a start that failed).
  await open(page, '?port-taken');
  await button(page, '网络访问').click();
  await phone.getByRole('button', { name: '换端口' }).click();
  await port.fill('9090');
  await button(page, '开始').click();
  await expect(phone.locator('.failed')).toHaveText('端口 9090 被别的程序占用');
  await expect(phone.getByRole('status')).not.toContainText('没能开启');
  await expect(port).toBeVisible();
  await expect(button(page, '开始')).toBeVisible();
  await expect(phone.locator('svg.qr')).toHaveCount(0);
});

test('网络访问: 同一网络\'s port changed while Cloudflare\'s link is up says the link will close, and closes it without calling it a failure', async ({ page }) => {
  await open(page);
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  const near = page.getByRole('radio', { name: '同一网络 / 反代' }), anywhere = page.getByRole('radio', { name: '任何网络' });
  await anywhere.click();
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('https://quiet-river-1234.trycloudflare.com/');
  await near.click();
  await phone.getByRole('button', { name: '换端口' }).click();
  await phone.getByRole('textbox', { name: '端口' }).fill('8765');
  await expect(phone.locator('.note.caution')).toHaveText('换端口后二维码要重新扫，Cloudflare 链接会关闭');
  await button(page, '开始').click();
  await expect(phone.locator('.address')).toHaveText('http://192.168.1.20:8765/');
  await anywhere.click();
  await expect(phone.getByRole('status')).toContainText('外网链接已关闭');
  await expect(phone.getByText('没能生成外网链接')).toHaveCount(0);
  await expect(anywhere.locator('.on')).toHaveCount(0);
});

test('typing into a field lets the input method\'s candidate window show above the panel, and Return or Esc that end its composition stay with it', async ({ page }) => {
  // 用户：在域名那里打字，联想框会出现在下方被覆盖. 简体拼音's candidate window sits at level 20 to 24, under the unpinned
  // panel's pop-up level (101): while a field has the focus the page tells the shell, which floats the panel meanwhile.
  await open(page);
  await page.evaluate(async (source) => {
    const shell = await eval(source);
    (window as unknown as { told: boolean[] }).told = [];
    shell.typing = (typing: boolean) => { (window as unknown as { told: boolean[] }).told.push(typing); return Promise.resolve(); };
  }, panelShell);
  const told = () => page.evaluate(() => (window as unknown as { told: boolean[] }).told);
  const typing = async () => (await told()).at(-1) ?? false;
  // A key as WebKit hands it over while 拼音 is composing: Return after the composition has ended, so only its key code
  // says so; Esc while it is still on.
  const imeKey = (field: ReturnType<Page['locator']>, key: string) => field.evaluate((element, key) => element.dispatchEvent(
    new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, keyCode: 229, isComposing: key === 'Escape' })), key);

  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  await phone.getByRole('button', { name: '换端口' }).click();
  const domain = phone.getByRole('textbox', { name: '域名/IP' }), port = phone.getByRole('textbox', { name: '端口' });
  await expect.poll(typing).toBe(true);
  // From the port to the domain is one stretch of typing: nothing goes back up in between.
  await domain.click();
  await page.waitForTimeout(100);
  expect(await told()).toEqual([true]);
  await port.click();
  await domain.click();
  await page.waitForTimeout(100);
  expect(await told()).toEqual([true]);
  await domain.click();
  await page.keyboard.type('meter.example.com');
  // Return that puts 拼音's letters in, and Esc that drops them: the page neither starts nor goes back.
  await imeKey(domain, 'Enter');
  await imeKey(domain, 'Escape');
  await page.waitForTimeout(300);
  await expect(phone).toBeVisible();
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await expect(button(page, '开始')).toBeVisible();
  // Return of its own saves it (its 应用 goes), starting nothing; 开始 starts the same network, the domain's code beside.
  await domain.press('Enter');
  await expect(phone.locator('.setup').getByRole('button', { name: '应用' })).toHaveCount(0);
  await expect(phone.locator('svg.qr')).toHaveCount(0);
  await button(page, '开始').click();
  await expect(phone.locator('svg.qr')).toHaveCount(2);
  // The focus out of the fields: the panel is back at its level.
  await expect.poll(typing).toBe(false);
  expect(await told()).toEqual([true, false]);
  await page.keyboard.press('Escape');
  await expect(phone).toHaveCount(0);

  // A question under its row the same: typing into it, and the input method's Return and Esc left to it.
  await page.locator('.row').filter({ hasText: 'ChatGPT 订阅' }).click();
  await page.getByText('订阅月费…').click();
  const field = page.locator('.ask .field');
  await expect(field).toBeFocused();
  await expect.poll(typing).toBe(true);
  await field.fill('30');
  await imeKey(field, 'Enter');
  await imeKey(field, 'Escape');
  await page.waitForTimeout(300);
  await expect(field).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(page.locator('.ask')).toHaveCount(0);
  await expect(page.getByRole('button', { name: /订阅月费/ })).toContainText('$30.00');
  await expect.poll(typing).toBe(false);
  // Told once as each field took the focus and once as it went, no more.
  expect(await told()).toEqual([true, false, true, false]);
});

test('网络访问: rapid double Enter with two different domains persists the second domain (PHONE-FORM-1)', async ({ page }) => {
  await open(page, '?mac');
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  const domain = phone.getByRole('textbox', { name: '域名/IP' });
  await expect(domain).toBeVisible();
  // Hold the first phoneDomainSet response while a second domain is typed and submitted via Enter.
  await page.evaluate(async () => {
    const { shell } = await import('/src/lib/backend.ts');
    const orig = shell.phoneDomainSet.bind(shell);
    const calls: string[] = [];
    let releaseFirst = () => {};
    const firstGate = new Promise<void>((resolve) => { releaseFirst = resolve; });
    (window as unknown as { __domainTest: { calls: string[]; releaseFirst: () => void } }).__domainTest = {
      calls,
      releaseFirst,
    };
    shell.phoneDomainSet = async (value: string) => {
      calls.push(value);
      if (calls.length === 1) await firstGate;
      return orig(value);
    };
  });
  await domain.fill('first.example.com');
  await domain.press('Enter');
  await domain.fill('second.example.com');
  await domain.press('Enter');
  await page.evaluate(() => (window as unknown as { __domainTest: { releaseFirst: () => void } }).__domainTest.releaseFirst());
  await expect(domain).toHaveValue('https://second.example.com');
  const calls = await page.evaluate(() => (window as unknown as { __domainTest: { calls: string[] } }).__domainTest.calls);
  expect(calls).toEqual(['first.example.com', 'second.example.com']);
  // Leaving and re-entering the page keeps the second domain.
  await page.getByRole('button', { name: '返回' }).click();
  await expect(phone).toHaveCount(0);
  await button(page, '网络访问').click();
  await expect(page.locator('.phone-page').getByRole('textbox', { name: '域名/IP' })).toHaveValue('https://second.example.com');
});

test('网络访问: clearing or reverting to empty while first submit is in flight still submits and persists empty (PHONE-FORM-1)', async ({ page }) => {
  await open(page, '?mac');
  await button(page, '网络访问').click();
  const phone = page.locator('.phone-page');
  const domain = phone.getByRole('textbox', { name: '域名/IP' });
  await expect(domain).toHaveValue('');
  await page.evaluate(async () => {
    const { shell } = await import('/src/lib/backend.ts');
    const orig = shell.phoneDomainSet.bind(shell);
    const calls: string[] = [];
    let releaseFirst = () => {};
    const firstGate = new Promise<void>((resolve) => { releaseFirst = resolve; });
    (window as unknown as { __emptyTest: { calls: string[]; releaseFirst: () => void } }).__emptyTest = {
      calls,
      releaseFirst,
    };
    shell.phoneDomainSet = async (value: string) => {
      calls.push(value);
      if (calls.length === 1) await firstGate;
      return orig(value);
    };
  });
  await domain.fill('first.example.com');
  await domain.press('Enter');
  // Submit an invalid draft mid-flight (must show error without clearing the in-flight target), then clear back to empty.
  await domain.fill('2.2..');
  await domain.press('Enter');
  await expect(phone.locator('.failed')).toBeVisible();
  await domain.fill('');
  await domain.press('Enter');
  await page.evaluate(() => (window as unknown as { __emptyTest: { releaseFirst: () => void } }).__emptyTest.releaseFirst());
  await expect.poll(() => page.evaluate(() => (window as unknown as { __emptyTest: { calls: string[] } }).__emptyTest.calls)).toEqual(['first.example.com', '']);
  await expect(domain).toHaveValue('');
  await page.getByRole('button', { name: '返回' }).click();
  await expect(phone).toHaveCount(0);
  await button(page, '网络访问').click();
  await expect(page.locator('.phone-page').getByRole('textbox', { name: '域名/IP' })).toHaveValue('');
});

test('LIVE-MIX-1: stopping the last tracked session preserves an active gateway in total rate and keeps stage working', async ({ page }) => {
  await open(page);
  const res = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { PhoneLive } = await import('/src/lib/phoneLive.svelte.ts');
    const today = (await backend.snapshot()).dashboard!;
    const makeDash = (magpieOut: number, claudeOut: number) => ({
      ...today,
      providers: today.providers.map((p) => {
        if (p.id === 'magpie') return { ...p, output: p.output + magpieOut, tokens: p.tokens + magpieOut * 10 };
        if (p.id === 'claude') return { ...p, output: p.output + claudeOut, tokens: p.tokens + claudeOut * 10 };
        return p;
      }),
    });
    const makeSessions = (claudeRunning: boolean) => ({
      label: '会话',
      children: [{
        key: 'claude:s1',
        tool: 'claude',
        label: 'Claude task',
        statusLight: claudeRunning ? 'new' : 'idle',
        detail: claudeRunning ? '运行中 1 分钟 · claude-opus-4-6' : '空闲 1 分钟 · claude-opus-4-6',
        children: [{ label: '10:00 · 10K Token · $0.05', detail: '2 次请求' }],
      }],
    });
    const live = new PhoneLive();
    const t0 = 1_700_000_000_000;
    live.take({ at: t0 / 1000, dashboard: makeDash(0, 0), sessions: makeSessions(true) as never, turns: {} }, t0);
    live.take({ at: (t0 + 2000) / 1000, dashboard: makeDash(2000, 500), sessions: makeSessions(true) as never, turns: {} }, t0 + 2000);
    // Claude stops while Magpie keeps writing (+2000 output tokens): Magpie must remain in total and state stays working.
    live.take({ at: (t0 + 4000) / 1000, dashboard: makeDash(4000, 500), sessions: makeSessions(false) as never, turns: {} }, t0 + 4000);
    return {
      state: live.state,
      rawTotalAt5s: live.feed.rateAt(t0 + 5000) ?? 0,
      rawMagpieAt5s: live.feed.rateAt(t0 + 5000, 'magpie') ?? 0,
      rawClaudeAt5s: live.feed.rateAt(t0 + 5000, 'claude') ?? 0,
      smoothTotalAt7s: live.feed.rate(t0 + 7000) ?? 0,
    };
  });
  expect(res.state).toBe('working');
  expect(res.rawClaudeAt5s).toBe(0);
  expect(res.rawMagpieAt5s).toBeGreaterThan(250);
  expect(Math.abs(res.rawTotalAt5s - res.rawMagpieAt5s)).toBeLessThan(1);
  expect(res.smoothTotalAt7s).toBeGreaterThan(200);
});

test('FOLD-MIGRATE-1: upgrades preserve legacy home-rows fold state while keeping explicit v2 folded choices', async ({ page }) => {
  const enableAllowCollapse = (target: Page) => target.route('**/fixtures/default.json*', async (route) => {
    const response = await route.fetch();
    const text = (await response.text())
      .replace(/((?:\\?"|')?allowCollapse(?:\\?"|')?\s*:\s*)(?:false|!1)/g, '$1true');
    await route.fulfill({ response, body: text });
  });

  // 1. Legacy user with allowCollapse=true and home-rows folded (`lists: []`, no `folded`): all 3 sections stay folded.
  await page.addInitScript(() => {
    localStorage.setItem('starmeter.expanded', JSON.stringify({ lists: [], sessions: [] }));
  });
  await enableAllowCollapse(page);
  await open(page);
  await expect(page.locator('.rows-fold[data-section="home-plans"]')).toHaveAttribute('aria-expanded', 'false');
  await expect(page.locator('.rows-fold[data-section="home-apis"]')).toHaveAttribute('aria-expanded', 'false');
  await expect(page.locator('.rows-fold[data-section="home-services"]')).toHaveAttribute('aria-expanded', 'false');

  // 2. Legacy user with allowCollapse=true and home-rows open (`lists: ['home-rows']`, no `folded`): all 3 stay open.
  const tab2 = await page.context().newPage();
  await tab2.addInitScript(() => {
    localStorage.setItem('starmeter.expanded', JSON.stringify({ lists: ['home-rows'], sessions: [] }));
  });
  await enableAllowCollapse(tab2);
  await open(tab2);
  await expect(tab2.locator('.rows-fold[data-section="home-plans"]')).toHaveAttribute('aria-expanded', 'true');
  await expect(tab2.locator('.rows-fold[data-section="home-apis"]')).toHaveAttribute('aria-expanded', 'true');
  await expect(tab2.locator('.rows-fold[data-section="home-services"]')).toHaveAttribute('aria-expanded', 'true');
  await tab2.close();

  // 3. New user with explicit v2 folded choice (`folded: ['home-apis']`): preserved untouched even with allowCollapse=true.
  const tab3 = await page.context().newPage();
  await tab3.addInitScript(() => {
    localStorage.setItem('starmeter.expanded', JSON.stringify({ lists: [], sessions: [], folded: ['home-apis'] }));
  });
  await enableAllowCollapse(tab3);
  await open(tab3);
  await expect(tab3.locator('.rows-fold[data-section="home-plans"]')).toHaveAttribute('aria-expanded', 'true');
  await expect(tab3.locator('.rows-fold[data-section="home-apis"]')).toHaveAttribute('aria-expanded', 'false');
  await expect(tab3.locator('.rows-fold[data-section="home-services"]')).toHaveAttribute('aria-expanded', 'true');
  await tab3.close();
});

test('LIVE-IDLE-HISTORY-1: standby 30s history preserves usage with precision while real sleep stays cut and post-sleep request resumes cleanly', async ({ page }) => {
  await open(page);
  const res = await page.evaluate(async () => {
    const { backend } = await import('/src/lib/backend.ts');
    const { PhoneLive } = await import('/src/lib/phoneLive.svelte.ts');
    const today = (await backend.snapshot()).dashboard!;
    const makeProviders = (out: number) => today.providers.map((p) => (
      p.id === 'magpie'
        ? { id: p.id, available: true, summaryIncluded: true, tokens: p.tokens + out * 10, output: p.output + out, cost: (p.cost ?? 0) + out * 0.0001 }
        : { id: p.id, available: p.available, summaryIncluded: p.summaryIncluded, tokens: p.tokens, output: p.output, cost: p.cost }
    ));
    const makeDash = (out: number) => ({
      ...today,
      providers: today.providers.map((p) => (
        p.id === 'magpie'
          ? { ...p, tokens: p.tokens + out * 10, output: p.output + out, cost: (p.cost ?? 0) + out * 0.0001 }
          : p
      )),
    });
    const t0 = 1_700_000_000;

    // 1. Normal 30s idle standby: +1000 output at 30s and +1000 at 60s, page opens at 61s.
    const standby = new PhoneLive();
    standby.take({
      at: t0 + 61,
      dashboard: makeDash(2000),
      sessions: null,
      turns: {},
      history: [
        { at: t0, date: today.date, rangeKey: today.rangeKey, providers: makeProviders(0), idle: true },
        { at: t0 + 30, date: today.date, rangeKey: today.rangeKey, providers: makeProviders(1000), idle: true },
        { at: t0 + 60, date: today.date, rangeKey: today.rangeKey, providers: makeProviders(2000), idle: true },
      ],
    }, (t0 + 61) * 1000);
    const standbyUsageEvents = standby.events.filter((e) => e.kind === 'usage');
    const standbyCumulativeOut = standby.feed.samples.at(-1)!.output - standby.feed.samples[0].output;
    const standbyRateAtOpen = standby.rate((t0 + 61) * 1000);
    const standbyStateAtOpen = standby.state;
    // After 4s of fine-grained live readings, instantaneous speed becomes ready again.
    standby.take({ at: t0 + 63, dashboard: makeDash(2000), sessions: null, turns: {} }, (t0 + 63) * 1000);
    standby.take({ at: t0 + 65, dashboard: makeDash(2000), sessions: null, turns: {} }, (t0 + 65) * 1000);
    const standbyReadyLater = standby.ready();

    // 2. Real sleep (120s jump, +5000 during sleep) + first fine-grained request after wake (+500 at 122s).
    const slept = new PhoneLive();
    slept.take({
      at: t0 + 121,
      dashboard: makeDash(5000),
      sessions: null,
      turns: {},
      history: [
        { at: t0, date: today.date, rangeKey: today.rangeKey, providers: makeProviders(0), idle: true },
        { at: t0 + 120, date: today.date, rangeKey: today.rangeKey, providers: makeProviders(5000), gap: true },
      ],
    }, (t0 + 121) * 1000);
    const sleptEventsBeforeWakeReq = slept.events.filter((e) => e.kind === 'usage').length;
    const sleptOutBeforeWakeReq = slept.feed.samples.at(-1)!.output - slept.feed.samples[0].output;
    const sleptRateBeforeWakeReq = slept.rate((t0 + 121) * 1000);
    // First real request after waking adds +500 output: must be counted cleanly (500, not 5500 and not 0).
    slept.take({ at: t0 + 123, dashboard: makeDash(5500), sessions: null, turns: {} }, (t0 + 123) * 1000);
    const sleptEventsAfterWakeReq = slept.events.filter((e) => e.kind === 'usage');
    const sleptOutAfterWakeReq = slept.feed.samples.at(-1)!.output - slept.feed.samples[0].output;

    return {
      standbyUsageCount: standbyUsageEvents.length,
      standbyPrecisionNote: standbyUsageEvents.every((e) => e.what.includes('后台约 30 秒内')),
      standbyCumulativeOut,
      standbyRateAtOpen,
      standbyStateAtOpen,
      standbyReadyLater,
      sleptEventsBeforeWakeReq,
      sleptOutBeforeWakeReq,
      sleptRateBeforeWakeReq,
      sleptEventsAfterCount: sleptEventsAfterWakeReq.length,
      sleptOutAfterWakeReq,
      sleptStateAfter: slept.state,
    };
  });
  expect(res.standbyUsageCount).toBe(2);
  expect(res.standbyPrecisionNote).toBe(true);
  expect(res.standbyCumulativeOut).toBe(2000);
  expect(res.standbyRateAtOpen).toBeNull();
  expect(res.standbyStateAtOpen).toBe('working');
  expect(res.standbyReadyLater).toBe(true);
  expect(res.sleptEventsBeforeWakeReq).toBe(0);
  expect(res.sleptOutBeforeWakeReq).toBe(0);
  expect(res.sleptRateBeforeWakeReq).toBeNull();
  expect(res.sleptEventsAfterCount).toBe(1);
  expect(res.sleptOutAfterWakeReq).toBe(500);
  expect(res.sleptStateAfter).toBe('working');
});
