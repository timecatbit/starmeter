<script lang="ts">
  import ModelEffort from './ModelEffort.svelte';
  // 历史 on 网页版 (PhoneStage): on desktop (1320px full width), renders a clean request log table spanning both columns
  // (时间, AGENT, 模型, 输入, 输出, 缓存命中, 费用, plus 耗时 / 速度 / 状态 when present) with search, visually distinct
  // segmented filter groups (范围 vs 来源), keyset cursor pagination (safe when new requests arrive), and live head updates;
  // on narrow mobile screens, renders clean expandable glass cards.
  import { untrack } from 'svelte';
  import { backend } from '../lib/backend';
  import { toolColour } from '../lib/colors';
  import {
    historyCacheRate, historyCost, historySec, historySpeed, historyStatusKind, historyTime, historyTokens,
    mergeHistoryHead, mergeHistoryTail,
  } from '../lib/historyFormat';
  import { t } from '../lib/i18n.svelte';
  import { panel } from '../lib/ui.svelte';
  import type { HistoryItem, HistoryPage } from '../lib/types';

  let { desk = false, liveVersion = 0 }: { desk?: boolean; liveVersion?: number } = $props();

  const PAGE = 50;
  const HEAD_MIN_MS = 2_500;

  let items = $state<HistoryItem[]>([]);
  let total = $state(0);
  let archivedCount = $state(0);
  let hasMore = $state(false);
  let timeZone = $state<string | undefined>(undefined);
  let sources = $state<HistoryPage['sources']>([]);
  let loading = $state(true);
  let loadingMore = $state(false);
  let opened = $state(new Set<string>());

  let query = $state('');
  let debounced = $state('');
  let source = $state('all');
  let scope = $state<'all' | 'recent' | 'archived'>('all');
  let seq = 0;
  let headInFlight = false;
  let lastHeadAt = 0;
  let seenLiveVersion = 0;

  $effect(() => {
    const raw = query;
    const timer = setTimeout(() => { debounced = raw.trim(); }, 180);
    return () => clearTimeout(timer);
  });

  async function load(append = false) {
    if (append && (loading || loadingMore)) return;
    const turn = ++seq;
    const tail = append && items.length ? items[items.length - 1] : null;
    if (append) {
      loadingMore = true;
    } else {
      loading = true;
      loadingMore = false;
    }
    try {
      const page = await backend.history({
        limit: PAGE,
        beforeTs: tail?.ts,
        beforeId: tail?.id,
        source: source === 'all' ? undefined : source,
        q: debounced || undefined,
        scope,
      });
      if (turn !== seq) return;
      items = append ? mergeHistoryTail(items, page.items) : mergeHistoryHead([], page.items);
      total = page.total;
      archivedCount = page.archivedCount;
      hasMore = page.hasMore;
      sources = page.sources;
      if (page.timeZone) timeZone = page.timeZone;
      lastHeadAt = Date.now();
    } catch {
      if (turn !== seq) return;
      if (!append) { items = []; total = 0; hasMore = false; }
    } finally {
      if (turn === seq) {
        loading = false;
        loadingMore = false;
      } else if (append) {
        loadingMore = false;
      }
    }
  }

  /** Pull newly landed requests at the top without wiping loaded pages, open cards, or in-flight load-more turns. */
  async function refreshHead() {
    if (loading || loadingMore || headInFlight || scope === 'archived') return;
    const now = Date.now();
    if (now - lastHeadAt < HEAD_MIN_MS) return;
    const snapSeq = seq;
    const wasEmpty = items.length === 0;
    headInFlight = true;
    lastHeadAt = now;
    try {
      const page = await backend.history({
        limit: PAGE,
        source: source === 'all' ? undefined : source,
        q: debounced || undefined,
        scope,
      });
      if (snapSeq !== seq) return;
      const existingIds = new Set(items.map((row) => row.id));
      const overlaps = items.length === 0 || page.items.some((row) => existingIds.has(row.id));
      items = overlaps ? mergeHistoryHead(items, page.items) : mergeHistoryHead([], page.items);
      total = page.total;
      archivedCount = page.archivedCount;
      sources = page.sources;
      if (page.timeZone) timeZone = page.timeZone;
      if (wasEmpty || !overlaps) hasMore = page.hasMore;
    } catch { /* keep current rows on transient poll failure */ } finally {
      headInFlight = false;
    }
  }

  $effect(() => {
    void debounced; void source; void scope;
    untrack(() => { void load(false); });
  });

  $effect(() => {
    const v = liveVersion;
    if (v <= 0) return;
    if (seenLiveVersion === 0) {
      seenLiveVersion = v;
      return;
    }
    if (v !== seenLiveVersion) {
      seenLiveVersion = v;
      untrack(() => { void refreshHead(); });
    }
  });

  function toggleRow(id: string) {
    const next = new Set(opened);
    if (next.has(id)) next.delete(id); else next.add(id);
    opened = next;
  }

  const hasMs = $derived(items.some((row) => row.ms != null && row.ms > 0));
  const hasSpeed = $derived(items.some((row) => row.speed != null && row.speed > 0));
  const hasStatus = $derived(items.some((row) => row.status != null));
</script>

<div class="stage-history" class:desk>
  <div class="toolbar">
    <input
      class="search"
      type="search"
      bind:value={query}
      placeholder={t('搜索模型、供应商、项目…')}
      aria-label={t('搜索模型、供应商、项目…')}
    />
    <div class="filter-groups">
      <div class="seg-group">
        <span class="seg-label">{t('范围')}</span>
        <div class="seg" role="group" aria-label={t('范围')}>
          <button type="button" class="seg-btn" class:active={scope === 'all'} aria-pressed={scope === 'all'} onclick={() => (scope = 'all')}>{t('全部记录')}</button>
          <button type="button" class="seg-btn" class:active={scope === 'recent'} aria-pressed={scope === 'recent'} onclick={() => (scope = 'recent')}>{t('近 30 天')}</button>
          {#if archivedCount > 0 || scope === 'archived'}
            <button type="button" class="seg-btn" class:active={scope === 'archived'} aria-pressed={scope === 'archived'} onclick={() => (scope = 'archived')}>{t('已归档')}</button>
          {/if}
        </div>
      </div>
      {#if sources.length > 1}
        <span class="group-sep" aria-hidden="true"></span>
        <div class="seg-group">
          <span class="seg-label">{t('来源')}</span>
          <div class="seg" role="group" aria-label={t('来源')}>
            <button type="button" class="seg-btn" class:active={source === 'all'} aria-pressed={source === 'all'} onclick={() => (source = 'all')}>{t('全部来源')}</button>
            {#each sources as s (s.id)}
              <button type="button" class="seg-btn" class:active={source === s.id} aria-pressed={source === s.id} onclick={() => (source = s.id)}>{s.name}</button>
            {/each}
          </div>
        </div>
      {/if}
    </div>
    <div class="summary num">
      <span>{total === 1 ? t('共 1 条') : t('共 {n} 条', { n: total.toLocaleString('en-US') })}</span>
      {#if archivedCount > 0}
        <span class="sep">·</span>
        <span>{t('已归档 {n} 条', { n: archivedCount.toLocaleString('en-US') })}</span>
      {/if}
    </div>
  </div>

  {#if loading && !items.length}
    <p class="empty">{t('正在读取…')}</p>
  {:else if !items.length}
    <p class="empty">{t('暂无请求记录')}</p>
  {:else if desk}
    <div class="table-wrap">
      <table class="history-table">
        <thead>
          <tr>
            <th>{t('时间')}</th>
            <th>AGENT</th>
            <th>{t('模型')}</th>
            <th>{t('输入')}</th>
            <th>{t('输出')}</th>
            <th>{t('缓存命中')}</th>
            <th>{t('费用')}</th>
            {#if hasMs}<th>{t('耗时')}</th>{/if}
            {#if hasSpeed}<th>{t('速度')}</th>{/if}
            {#if hasStatus}<th>{t('状态')}</th>{/if}
          </tr>
        </thead>
        <tbody>
          {#each items as row (row.id)}
            {@const statusKind = historyStatusKind(row.status)}
            <tr>
              <td class="num muted nowrap">{historyTime(row.ts, timeZone)}</td>
              <td class="nowrap">
                <span class="agent-cell">
                  <span class="tool-dot" style:background={toolColour(row.source, panel.dark)} aria-hidden="true"></span>
                  <span>{row.agent || row.toolName}</span>
                </span>
              </td>
              <td class="mono clip" title={[row.requestedModel && row.requestedModel !== row.model ? `${t('请求模型')}: ${row.requestedModel}` : null, row.provider, row.account, row.project ? (row.project === 'ChatGPT 项目' || row.project === 'ChatGPT 对话' ? t(row.project) : row.project) : null].filter(Boolean).join(' · ') || row.model}>
                <ModelEffort model={row.model} effort={row.effort} />
                {#if row.archived}<span class="tag">{t('归档')}</span>{/if}
              </td>
              <td class="num">{historyTokens(row.input)}</td>
              <td class="num">{historyTokens(row.output)}</td>
              <td class="num">{historyCacheRate(row.cacheRate)}</td>
              <td class="num strong">{historyCost(row.cost)}</td>
              {#if hasMs}<td class="num" title={row.ttftMs != null ? `${t('首字耗时')} ${historySec(row.ttftMs)}` : ''}>{historySec(row.ms)}</td>{/if}
              {#if hasSpeed}<td class="num">{historySpeed(row.speed)}</td>{/if}
              {#if hasStatus}
                <td class="num nowrap">
                  {#if row.status != null}
                    <span class="status {statusKind}"><span class="status-dot"></span>{row.status}</span>
                  {:else}
                    <span class="muted">—</span>
                  {/if}
                </td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    <div class="cards">
      {#each items as row (row.id)}
        {@const open = opened.has(row.id)}
        {@const statusKind = historyStatusKind(row.status)}
        <div class="card" class:open>
          <button class="card-head" onclick={() => toggleRow(row.id)} aria-expanded={open}>
            <div class="c-line1">
              <span class="tool-dot" style:background={toolColour(row.source, panel.dark)} aria-hidden="true"></span>
              <span class="c-model"><ModelEffort model={row.model} effort={row.effort} /></span>
              <span class="c-cost num">{historyCost(row.cost)}</span>
            </div>
            <div class="c-line2 num">
              <span>{row.agent || row.toolName}</span>
              <span class="sep">·</span>
              <span>{historyTokens(row.input)} / {historyTokens(row.output)}</span>
              {#if row.ms != null}<span class="sep">·</span><span>{historySec(row.ms)}</span>{/if}
              {#if row.speed != null}<span class="sep">·</span><span>{Math.round(row.speed)} t/s</span>{/if}
              <span class="c-when">{historyTime(row.ts, timeZone)}</span>
            </div>
          </button>
          {#if open}
            <div class="c-detail num">
              {#if row.requestedModel && row.requestedModel !== row.model}
                <div class="kv"><span>{t('请求模型')}</span><span>{row.requestedModel}</span></div>
              {/if}
              {#if row.provider || row.account}
                <div class="kv"><span>{t('供应商·账号')}</span><span>{[row.provider, row.account].filter(Boolean).join(' · ')}</span></div>
              {/if}
              {#if row.auth || row.protocol}
                <div class="kv"><span>{t('通道')}</span><span>{[row.auth, row.protocol].filter(Boolean).join(' · ')}</span></div>
              {/if}
              {#if row.cacheRate != null}
                <div class="kv"><span>{t('缓存命中率')}</span><span>{historyCacheRate(row.cacheRate)}</span></div>
              {/if}
              {#if row.ttftMs != null}
                <div class="kv"><span>{t('首字耗时')}</span><span>{historySec(row.ttftMs)}</span></div>
              {/if}
              {#if row.status != null}
                <div class="kv"><span>{t('状态')}</span><span class="status {statusKind}"><span class="status-dot"></span>{row.status}</span></div>
              {/if}
              {#if row.project}
                <div class="kv"><span>{t('项目')}</span><span>{row.project === 'ChatGPT 项目' || row.project === 'ChatGPT 对话' ? t(row.project) : row.project}</span></div>
              {/if}
            </div>
          {/if}
        </div>
      {/each}
    </div>
  {/if}

  {#if hasMore}
    <button class="load-more" disabled={loadingMore} onclick={() => void load(true)}>
      {loadingMore ? t('正在读取…') : t('加载更多')}
    </button>
  {/if}
</div>

<style>
  .stage-history { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
  .toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
  .search {
    flex: 1 1 220px; min-width: 180px; max-width: 340px; height: 34px; padding: 0 12px;
    border-radius: 10px; border: 0.5px solid var(--glass-edge); background: var(--glass);
    color: var(--ink); font-size: 13px; outline: none;
  }
  .search::placeholder { color: var(--ink-3); }
  .search:focus { border-color: var(--star); }
  .filter-groups { display: flex; flex-wrap: wrap; align-items: center; gap: 10px 12px; min-width: 0; }
  .seg-group { display: inline-flex; align-items: center; gap: 7px; max-width: 100%; min-width: 0; }
  .seg-label { flex: none; font-size: 11px; font-weight: 500; color: var(--ink-3); letter-spacing: 0.02em; }
  .seg {
    display: inline-flex; align-items: center; gap: 2px; padding: 3px; border-radius: 999px;
    background: var(--glass); box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    max-width: 100%; overflow-x: auto; scrollbar-width: none; -webkit-overflow-scrolling: touch;
  }
  .seg::-webkit-scrollbar { display: none; }
  .seg-btn {
    flex: none; white-space: nowrap; height: 26px; padding: 0 11px; border-radius: 999px;
    font-size: 12px; font-weight: 500; color: var(--ink-2); background: transparent;
    transition: background-color 0.16s, color 0.16s, box-shadow 0.16s;
  }
  .seg-btn:hover { color: var(--ink); }
  .seg-btn.active {
    background: var(--pill); color: var(--ink); font-weight: 600;
    box-shadow: 0 1px 8px var(--pill-glow), inset 0 0 0 0.5px var(--glass-edge);
  }
  .group-sep { flex: none; width: 1px; height: 16px; background: var(--glass-edge); opacity: 0.9; }
  .stage-history:not(.desk) .group-sep { display: none; }
  .summary { margin-left: auto; display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--ink-3); }
  .sep { opacity: 0.5; }
  .empty { margin: 24px 0; text-align: center; font-size: 13px; color: var(--ink-3); }

  .table-wrap {
    overflow-x: auto; border-radius: 20px; background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .history-table { width: 100%; border-collapse: collapse; font-size: 12.5px; color: var(--ink); }
  .history-table th {
    padding: 12px 10px; text-align: center; font-size: 11px; font-weight: 600;
    color: var(--ink-3); border-bottom: 0.5px solid var(--glass-edge); white-space: nowrap;
  }
  .history-table td {
    padding: 10px; text-align: center;
    border-bottom: 0.5px solid color-mix(in srgb, var(--glass-edge) 60%, transparent);
    vertical-align: middle;
  }
  .history-table tbody tr:last-child td { border-bottom: 0; }
  .history-table tbody tr:hover { background: color-mix(in srgb, var(--glass-strong) 45%, transparent); }
  .nowrap { white-space: nowrap; }
  .muted { color: var(--ink-2); }
  .strong { font-weight: 600; }
  .mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 11.5px; }
  .clip { max-width: 240px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .agent-cell { display: inline-flex; align-items: center; gap: 7px; font-weight: 500; }
  .tool-dot { flex: none; width: 7px; height: 7px; border-radius: 50%; }
  .tag {
    display: inline-block; padding: 1px 6px; border-radius: 5px; font-size: 10px;
    color: var(--ink-2); background: var(--glass-strong); margin-left: 4px;
  }
  .status { display: inline-flex; align-items: center; gap: 5px; font-weight: 500; }
  .status-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--ink-3); }
  .status.ok .status-dot { background: var(--good); }
  .status.warn .status-dot { background: var(--warn); }
  .status.err .status-dot { background: #ef4444; }

  .cards { display: flex; flex-direction: column; gap: 10px; }
  .card {
    border-radius: 16px; background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    overflow: hidden;
  }
  .card-head { width: 100%; padding: 11px 13px; text-align: left; display: flex; flex-direction: column; gap: 4px; }
  .c-line1 { display: flex; align-items: center; gap: 7px; min-width: 0; }
  .c-model { flex: 1; min-width: 0; font-size: 13px; font-weight: 600; color: var(--ink); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .c-cost { flex: none; font-size: 13px; font-weight: 600; color: var(--ink); }
  .c-line2 { display: flex; align-items: center; gap: 5px; padding-left: 14px; font-size: 11.5px; color: var(--ink-2); }
  .c-when { margin-left: auto; color: var(--ink-3); }
  .c-detail {
    padding: 8px 13px 11px 27px; border-top: 0.5px solid var(--glass-edge);
    display: flex; flex-direction: column; gap: 5px; font-size: 12px;
  }
  .kv { display: flex; justify-content: space-between; gap: 10px; }
  .kv span:first-child { color: var(--ink-3); flex: none; }
  .kv span:last-child { color: var(--ink); text-align: right; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .load-more {
    align-self: center; height: 36px; padding: 0 20px; border-radius: 999px;
    font-size: 13px; font-weight: 600; color: var(--star);
    background: var(--glass); box-shadow: inset 0 0 0 0.5px var(--glass-edge);
  }
  .load-more:disabled { opacity: 0.5; }
</style>
