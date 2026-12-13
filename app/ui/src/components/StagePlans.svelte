<script lang="ts">
  // Full-width sections for subscriptions (订阅), API services (API 服务), and other services (其他), on the page's own
  // two columns where there is room: every row as tall as its tallest card, each card read from its top down, and an
  // odd last card across the whole row (用户：东一块西一块的). Everyday info (window
  // bars, reset hints, reserve credits, per-key balances) is readable right on the card; a click opens the detail drawer.
  import { onMount } from 'svelte';
  import { barColor, usageColor } from '../lib/colors';
  import { configured, usageShare } from '../lib/detail';
  import { t } from '../lib/i18n.svelte';
  import { panel } from '../lib/ui.svelte';
  import type { Entry } from '../lib/types';
  import { SvelteSet } from 'svelte/reactivity';
  import MoreButton from './MoreButton.svelte';
  import Glyph from './Glyph.svelte';

  let { entries, enter = true, devicePrefix = false, sectionTitle, onselect }: {
    entries: Entry[];
    enter?: boolean;
    /** When true (Hub device page), prefix headings with "这台设备的…" so scope is unmistakable. */
    devicePrefix?: boolean;
    /** Optional top-level section title (e.g. "最新状态" on Hub) separating live quota/API cards from historical usage. */
    sectionTitle?: string;
    onselect?: (entry: Entry) => void;
  } = $props();

  const API_KEYS = new Set([
    'chatgpt-api', 'claude-api', 'deepseek', 'deepseek-api',
    'gemini-api', 'grok-api', 'kimi-api', 'minimax-api', 'qoder-api',
  ]);
  const SUB_KEYS = new Set([
    'chatgpt', 'claude-subscription', 'cursor-subscription', 'gemini-subscription',
    'grok-subscription', 'kimi-subscription', 'minimax', 'minimax-subscription', 'qoder-subscription',
  ]);

  const rows = $derived(entries.filter((e) => !e.separator && !e.section && e.label));
  const isPlan = (e: Entry) => e.category === 'subscription' || usageShare(e) !== null || (!!e.module && SUB_KEYS.has(e.module));
  const isApi = (e: Entry) => !isPlan(e) && (e.category === 'api' || (!!e.module && API_KEYS.has(e.module)) || /\bAPI$/i.test(e.label));

  const plans = $derived(rows.filter(isPlan));
  const apis = $derived(rows.filter(isApi));
  const others = $derived(rows.filter((e) => !isPlan(e) && !isApi(e)));

  const R = 22, C = 2 * Math.PI * R;
  let filled = $state(false);
  onMount(() => {
    if (!enter || panel.reduceMotion) { filled = true; return; }
    const timer = setTimeout(() => (filled = true), 380);
    return () => clearTimeout(timer);
  });

  function split(value: string | undefined) {
    if (!value) return { lead: '', figure: '', tail: '' };
    const before = /^(本周已用|本週已用|已用) (.+)$/.exec(value);
    if (before) return { lead: before[1], figure: before[2], tail: '' };
    const after = /^(\d[\d.]*%) (.+)$/.exec(value);
    return after ? { lead: '', figure: after[1], tail: after[2] } : { lead: '', figure: value, tail: '' };
  }

  /** A plan's own three limits share one line, none left alone under half the card, as on the panel's homepage; a
   *  model group's line is its five hours and its week (Gemini 订阅), and four limits make two even lines. */
  function across(e: Entry) {
    const bars = e.gauges ?? [];
    return bars.length === 3 && !bars.some((bar) => bar.group) ? 3 : 2;
  }

  function lines(e: Entry) {
    const bars = e.gauges ?? [];
    if (!bars.length) return [];
    const n = across(e);
    const count = Math.max(...bars.map((bar) => Math.floor(bar.place / n))) + 1;
    return Array.from({ length: count }, (_, line) => {
      const meters = Array.from({ length: n }, (_, column) => bars.find((bar) => bar.place === line * n + column));
      const named = meters.find((bar) => bar?.group);
      return { group: named?.group, marks: named?.marks ?? [], meters };
    });
  }

  /** Concise secondary line on a subscription card (reserve / nearest reset / stale timestamp) so users rarely need to click in. */
  function planHint(e: Entry): string | null {
    const parts: string[] = [];
    if (e.detail) parts.push(e.detail);
    const children = (e.children ?? []).filter((c) => !c.separator && !c.action && !c.href && c.label);
    // Surface reserve or nearest reset time if present.
    const reserve = children.find((c) => /^(Credits|额外用量|額外用量|按需用量|Extra usage|On-demand)/i.test(c.label) && c.value);
    if (reserve && !(e.value ?? '').includes(reserve.value ?? '')) {
      parts.push(`${reserve.label} ${reserve.value}`);
    }
    const resetRow = children.find((c) => c.detail && /(重置于|重置於|Resets)/i.test(c.detail));
    if (resetRow?.detail) {
      const resetPart = resetRow.detail.split(' · ').find((s) => /(重置于|重置於|Resets)/i.test(s));
      if (resetPart) parts.push(resetPart);
    }
    if (e.asOfLabel) parts.push(t('截至 {time}', { time: e.asOfLabel }));
    if (!parts.length) return null;
    return parts.slice(0, 2).join(' · ');
  }

  const expanded = new SvelteSet<string>();

  function toggle(key: string) {
    if (expanded.has(key)) expanded.delete(key);
    else expanded.add(key);
  }

  function apiKeySummaries(e: Entry) {
    const children = (e.children ?? []).filter((c) => !c.separator && !c.action && !c.href && c.label);
    const keys = children.filter((c) => {
      if (!c.value) return false;
      const src = c.source?.label ?? c.label;
      if (/^(来源|來源|Source|更新于|更新於|上次更新|刚刚更新|Updated|Key 状态|Key Status|组织 ID|Team ID|站点|站點)/i.test(src)) {
        return false;
      }
      return true;
    });
    // When there's only 1 key and its value is identical to the card's headline value, still show key name if non-generic, or skip duplicate clutter.
    if (keys.length === 1 && keys[0].value === e.value) {
      const status = (keys[0].children ?? []).find((s) => (s.source?.label ?? s.label) === 'Key 状态' || (s.source?.label ?? s.label) === '今天' || (s.source?.label ?? s.label) === '本月');
      if (status?.value) {
        return [{ label: `${keys[0].label} · ${status.label}`, value: status.value }];
      }
      return [{ label: keys[0].label, value: keys[0].value ?? '' }];
    }
    return keys.map(key => ({ label: key.label, value: key.value ?? '' }));
  }

  const cols = (n: number) => (n <= 1 ? 1 : 2);

  const tint = $derived(panel.dark ? 'rgb(230,230,240)' : 'rgb(30,40,80)');
</script>

{#if sectionTitle && (plans.length || apis.length || others.length)}
  <h2 class="latest-title">{sectionTitle}</h2>
{/if}

{#if plans.length}
  <section class="service-group">
    <div class="group-head">{devicePrefix ? t('这台设备的订阅') : t('订阅')}</div>
    <div class="plans" data-cols={cols(plans.length)}>
      {#each plans as e, i (e.module ?? e.label)}
        {@const used = usageShare(e) ?? 0}
        {@const level = e.shareLevel ?? e.usageLevel}
        {@const words = split(e.value)}
        {@const hint = planHint(e)}
        {@const key = 'subscription:' + (e.module ?? e.label)}
        {@const open = expanded.has(key)}
        <div
          class="plan interactive"
          class:enter={enter && !panel.reduceMotion}
          style:--order={i}
        >
          <button type="button" class="plan-main" onclick={() => onselect?.(e)}>
            <div class="dial" style:--level={barColor(level, panel.dark)}>
              <svg width="56" height="56" viewBox="0 0 56 56" aria-hidden="true">
                <circle cx="28" cy="28" r={R} class="dial-track" />
                <circle cx="28" cy="28" r={R} class="dial-fill" transform="rotate(-90 28 28)"
                  style:stroke-dasharray="{(filled ? Math.max(0.02, used) : 0) * C} {C}" style:transition-delay="{i * 60}ms" />
              </svg>
              <span class="dial-mark"><Glyph image={e.image} template={e.template} symbol={e.symbol} size={18} {tint} /></span>
            </div>
            <div class="plan-body">
              <div class="plan-top">
                <span class="plan-title-wrap">
                  <span class="plan-name">{e.label}</span>
                  {#if e.accounts && e.accounts.length >= 2}
                    <span class="acct-count">{t('{n} 个账号', { n: e.accounts.length })}</span>
                  {/if}
                </span>
                <span class="plan-value num" style:color={usageColor(e.usageLevel) === 'var(--label)' ? 'var(--ink)' : usageColor(e.usageLevel) ?? 'var(--ink)'}>{#if words.lead}<span
                    class="said lead">{words.lead}</span>{/if}{words.figure}{#if words.tail}<span class="said tail">{words.tail}</span>{/if}</span>
                <svg class="detail-arrow" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5L8 6l-3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>
              </div>
              {#if e.accounts && e.accounts.length >= 2}
                <div class="acct-list">
                  {#each (open ? e.accounts : e.accounts.slice(0, 2)) as acc, ai (acc.fingerprint || acc.label + ai)}
                    {@const accGauges = (acc.gauges ?? []).slice(0, 2)}
                    {@const accPct = acc.percent ?? 0}
                    <div class="acct-item" class:stale={acc.switched}>
                      <div class="acct-head">
                        <span class="acct-name">{acc.label}{#if acc.switched}<span class="acct-tag">{t('已切换')}</span>{/if}</span>
                        {#if acc.value}
                          <span class="acct-val num" style:color={usageColor(acc.usageLevel) === 'var(--label)' ? 'var(--ink)' : usageColor(acc.usageLevel) ?? 'var(--ink)'}>{acc.value}</span>
                        {/if}
                      </div>
                      {#if accGauges.length}
                        <div class="windows" class:single={accGauges.length === 1}>
                          {#each accGauges as g, k (k)}
                            <div class="window">
                              <span class="window-bar"><span class="window-fill" style:width="{filled ? Math.max(2, g.used) : 0}%" style:background={barColor(g.level, panel.dark)}
                                style:transition-delay="{i * 60 + (ai * 2 + k) * 45}ms"></span></span>
                              <span class="window-name"><span class="window-label">{g.label}</span><span class="num">{g.used}%</span></span>
                            </div>
                          {/each}
                        </div>
                      {:else if acc.percent !== undefined}
                        <div class="windows single">
                          <div class="window">
                            <span class="window-bar"><span class="window-fill" style:width="{filled ? Math.max(2, accPct) : 0}%" style:background={barColor(acc.shareLevel ?? acc.usageLevel, panel.dark)}
                              style:transition-delay="{i * 60 + Math.min(ai, 1) * 60}ms"></span></span>
                          </div>
                        </div>
                      {/if}
                    </div>
                  {/each}
                </div>
              {:else}
                {#if e.gauges && e.gauges.length >= 1}
                  {#each lines(e) as line, l (l)}
                    {#if line.group}
                      <div class="group">{line.group}{#each line.marks as mark, m (m)}<Glyph image={mark.image} template={mark.template} size={10} {tint} />{/each}</div>
                    {/if}
                    <div class="windows" class:single={e.gauges.length === 1} class:triple={across(e) === 3} style:--across={across(e)}>
                      {#each line.meters as g, k (k)}
                        {#if g || e.gauges.length > 1}
                          <div class="window">
                            {#if g}
                              <span class="window-bar"><span class="window-fill" style:width="{filled ? Math.max(2, g.used) : 0}%" style:background={barColor(g.level, panel.dark)}
                                style:transition-delay="{i * 60 + (l * 2 + k) * 45}ms"></span></span>
                              <span class="window-name"><span class="window-label">{g.label}</span><span class="num">{g.used}%</span></span>
                            {/if}
                          </div>
                        {/if}
                      {/each}
                    </div>
                  {/each}
                {/if}
                {#if hint}
                  <div class="plan-detail">{hint}</div>
                {/if}
              {/if}
            </div>
          </button>
          {#if e.accounts && e.accounts.length > 2}
            <MoreButton class="acct-more" kind="accounts" total={e.accounts.length} {open} onclick={() => toggle(key)} />
          {/if}
        </div>
      {/each}
    </div>
  </section>
{/if}

{#if apis.length}
  <section class="service-group">
    <div class="group-head">{devicePrefix ? t('这台设备的 API 服务') : t('API 服务')}</div>
    <div class="tiles apis" data-cols={cols(apis.length)}>
      {#each apis as e, i (e.module ?? e.label)}
        {@const state = configured(e.value)}
        {@const keys = apiKeySummaries(e)}
        {@const key = 'api:' + (e.module ?? e.label)}
        {@const open = expanded.has(key)}
        <div class="tile interactive" class:enter={enter && !panel.reduceMotion} class:attention={e.attention} style:--order={plans.length + i}>
          <button type="button" class="tile-main" onclick={() => onselect?.(e)}>
            <div class="tile-top">
              <span class="tile-head"><Glyph image={e.image} template={e.template} symbol={e.symbol} size={16} {tint} /><span class="tile-name">{e.label}</span></span>
              <svg class="detail-arrow" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5L8 6l-3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>
            </div>
            <span class="tile-value num" class:pill={e.attention}>{state === null ? e.value ?? '' : t(state ? '已配置' : '未配置')}</span>
            {#if keys.length}
              <div class="key-list">
                {#each (open ? keys : keys.slice(0, 3)) as k, j (j)}
                  <div class="key-item">
                    <span class="key-name">{k.label}</span>
                    <span class="key-val num">{k.value}</span>
                  </div>
                {/each}
              </div>
            {/if}
            {#if e.asOfLabel}<small class="plan-detail">{t('截至 {time}', { time: e.asOfLabel })}</small>{/if}
          </button>
          {#if keys.length > 3}
            <MoreButton class="key-more" kind="keys" total={keys.length} {open} onclick={() => toggle(key)} />
          {/if}
        </div>
      {/each}
    </div>
  </section>
{/if}

{#if others.length}
  <section class="service-group">
    <div class="group-head">{t('其他')}</div>
    <div class="tiles others" data-cols={cols(others.length)}>
      {#each others as e, i (e.module ?? e.label)}
        {@const state = configured(e.value)}
        <button
          type="button"
          class="tile interactive"
          class:enter={enter && !panel.reduceMotion}
          class:attention={e.attention}
          style:--order={plans.length + apis.length + i}
          onclick={() => onselect?.(e)}
        >
          <div class="tile-top">
            <span class="tile-head"><Glyph image={e.image} template={e.template} symbol={e.symbol} size={16} {tint} /><span class="tile-name">{e.label}</span></span>
            <svg class="detail-arrow" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5L8 6l-3.5 3.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>
          </div>
          <span class="tile-value num" class:pill={e.attention}>{state === null ? e.value ?? '' : t(state ? '已配置' : '未配置')}</span>
          {#if e.detail}<small class="plan-detail">{e.detail}</small>{/if}
          {#if e.asOfLabel}<small class="plan-detail">{t('截至 {time}', { time: e.asOfLabel })}</small>{/if}
        </button>
      {/each}
    </div>
  </section>
{/if}

<style>
  .latest-title {
    margin: 0 2px 12px;
    font-size: 17px;
    font-weight: 600;
    letter-spacing: -0.01em;
    color: var(--ink);
  }
  :global(.desk) .latest-title { font-size: 18px; font-weight: 650; letter-spacing: -0.01em; margin-bottom: 14px; }
  .service-group { container-type: inline-size; display: flex; flex-direction: column; gap: 10px; }
  .service-group + .service-group { margin-top: 18px; }
  .group-head {
    font-size: var(--type-section, 13px);
    font-weight: 600;
    color: var(--ink-2);
    letter-spacing: 0.01em;
    padding: 0 2px;
  }

  /* Two columns on the page's gutter where the group is wide enough (inside landscape phone's split pane too), every
     row as tall as its tallest card; an odd last card takes the whole row, so no slot is left empty (用户：有时候还是有些
     空隙) and every edge still meets the columns above. */
  .plans, .tiles { --cols: 1; --gap: var(--gutter, 12px); display: flex; flex-wrap: wrap; gap: var(--gap); align-items: stretch; }
  .plans > :global(*), .tiles > :global(*) { flex: 1 0 calc((100% - (var(--cols) - 1) * var(--gap)) / var(--cols)); min-width: 0; }

  @container (min-width: 600px) {
    .plans[data-cols='2'], .tiles[data-cols='2'] { --cols: 2; }
  }

  .plan-main, .tile-main {
    display: flex;
    width: 100%;
    text-align: left;
    cursor: pointer;
  }
  .plan-main { align-items: flex-start; gap: 14px; }
  .tile-main { flex-direction: column; gap: 8px; }
  .plan-main::after, .tile-main::after { content: ''; position: absolute; inset: 0; border-radius: inherit; }
  .interactive :global(.more) { position: relative; }
  .plan {
    container-type: inline-size;
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 14px 16px;
    border-radius: 20px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    text-align: left;
    min-width: 0;
  }
  .tile {
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 14px 16px;
    border-radius: 18px;
    background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
    text-align: left;
    min-width: 0;
  }
  .interactive {
    position: relative;
    box-sizing: border-box;
    cursor: pointer;
    transition: background-color 0.16s ease, box-shadow 0.16s ease, transform 0.16s ease;
  }
  .interactive:hover:not(:has(:global(.more):hover)) {
    background: color-mix(in srgb, var(--ink) 5%, var(--glass));
    box-shadow: inset 0 0 0 0.75px color-mix(in srgb, var(--ink) 22%, var(--glass-edge)), var(--lift);
  }
  .interactive:active:not(:has(:global(.more):active)) { transform: scale(0.992); }
  .detail-arrow {
    flex: none;
    color: var(--ink-3);
    opacity: 0.65;
    transition: transform 0.15s ease, opacity 0.15s ease;
  }
  .interactive:hover:not(:has(:global(.more):hover)) .detail-arrow { opacity: 1; transform: translateX(2px); }

  .enter { animation: card-in 0.5s cubic-bezier(0.22, 1, 0.36, 1) calc(min(var(--order), 8) * 0.035s) backwards; }
  @keyframes card-in { from { opacity: 0; transform: translateY(14px) scale(0.985); } }

  .dial { position: relative; flex: none; width: 56px; height: 56px; }
  .dial svg { display: block; }
  .dial-track { fill: none; stroke: var(--line-faint); stroke-width: 5; }
  .dial-fill {
    fill: none;
    stroke: var(--level);
    stroke-width: 5;
    stroke-linecap: round;
    transition: stroke-dasharray 1.1s cubic-bezier(0.22, 1, 0.36, 1);
    filter: drop-shadow(0 0 4px color-mix(in srgb, var(--level) 60%, transparent));
  }
  .dial-mark { position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; }

  /* Read from the card's top in a row taller than it; a card with less to say than its dial is tall sits beside the
     dial's middle, as before. */
  .plan-body { flex: 1; min-width: 0; min-height: 56px; display: flex; flex-direction: column; justify-content: center; gap: 6px; }
  .plan-top { display: flex; align-items: center; gap: 8px; }
  .plan-title-wrap { flex: 1; min-width: 0; display: flex; align-items: center; gap: 6px; }
  .plan-name { min-width: 0; font-size: var(--type-title, 15px); font-weight: 600; color: var(--ink); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .acct-count {
    flex: none;
    padding: 1px 7px;
    border-radius: 999px;
    font-size: 10.5px;
    font-weight: 500;
    color: var(--ink-2);
    background: var(--glass-strong, color-mix(in srgb, var(--ink) 8%, transparent));
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .acct-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 6px;
    border-top: 0.5px solid var(--line-faint);
  }
  .acct-item { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .acct-item.stale { opacity: 0.72; }
  .acct-head { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; font-size: 12px; }
  .acct-name { min-width: 0; display: inline-flex; align-items: center; gap: 5px; font-weight: 550; color: var(--ink); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .acct-tag {
    flex: none;
    padding: 0 5px;
    border-radius: 999px;
    font-size: 10px;
    font-weight: 500;
    color: var(--ink-2);
    background: var(--line-faint);
  }
  .acct-val { flex: none; font-size: 11.5px; font-weight: 600; white-space: nowrap; }
  .plan-value { flex: none; font-family: var(--rounded); font-size: var(--fig-m, 16px); font-weight: 600; white-space: nowrap; }
  .said { font-family: var(--text-face); font-size: var(--type-small, 11px); font-weight: 500; color: var(--ink-2); }
  .said.lead { margin-right: 4px; }
  .said.tail { margin-left: 4px; }
  .plan-detail { font-size: 11.5px; color: var(--ink-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; line-height: 1.4; }

  .windows { display: grid; grid-template-columns: repeat(var(--across, 2), minmax(0, 1fr)); gap: 6px 12px; }
  .windows.single { grid-template-columns: 1fr; }
  .window { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .window-bar { height: 4px; border-radius: 2px; background: var(--line-faint); overflow: hidden; }
  .window-fill { display: block; height: 100%; border-radius: 2px; transition: width 1.1s cubic-bezier(0.22, 1, 0.36, 1); }
  .window-name { display: flex; gap: 0.3em; min-width: 0; font-size: 11px; color: var(--ink-2); white-space: nowrap; }
  .window-label { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .window-name .num { flex: none; color: var(--ink); font-weight: 600; }
  .group { display: flex; align-items: center; gap: 4px; margin-bottom: -2px; font-size: 10.5px; color: var(--ink-3); }

  @container (max-width: 320px) {
    .plan-main { display: grid; grid-template-columns: 42px minmax(0, 1fr); align-items: center; gap: 10px; }
    .dial, .dial svg { width: 42px; height: 42px; }
    .plan-body { display: contents; }
    .plan-body > :not(.plan-top) { grid-column: 1 / -1; }
    .plan-top { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 2px 6px; }
    .plan-title-wrap { flex-wrap: wrap; gap: 3px 6px; }
    .plan-name, .plan-value { white-space: normal; overflow-wrap: anywhere; }
    .plan-value { grid-column: 1; }
    .plan-top .detail-arrow { grid-column: 2; grid-row: 1 / 3; }
    .windows { column-gap: 8px; }
    .acct-val { max-width: 64%; white-space: normal; overflow-wrap: anywhere; text-align: right; }
  }
  @container (max-width: 400px) {
    .windows.triple .window-name { flex-direction: column; gap: 1px; }
    .window-label { white-space: normal; overflow-wrap: anywhere; }
  }

  .tile-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .tile-head { display: flex; align-items: center; gap: 7px; min-width: 0; }
  .tile-name { font-size: 13px; font-weight: 550; color: var(--ink-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .tile-value { font-family: var(--rounded); font-size: 16px; font-weight: 600; line-height: 1.3; color: var(--ink); overflow-wrap: anywhere; }
  .tile-value.pill { align-self: flex-start; max-width: 100%; box-sizing: border-box; padding: 2px 10px; border-radius: 999px; font-size: 13px; color: var(--on-star); background: var(--star); }

  .key-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding-top: 6px;
    border-top: 0.5px solid var(--line-faint);
  }
  .key-item {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    font-size: 11.5px;
    color: var(--ink-2);
  }
  .key-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .key-val { flex: none; color: var(--ink); font-weight: 550; white-space: nowrap; }
</style>
