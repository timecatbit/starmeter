<script lang="ts">
  // 历史 on 网页版 (PhoneStage): on desktop (1320px full width), renders a Magpie-style 13-column request log table
  // spanning both columns (时间, AGENT, 请求模型, 供应商·账号, 实际模型, 输入, 输出, 缓存命中率, 费用, 首字耗时,
  // 耗时, 速度, 状态) with search, tool filter, archive scope (全部记录 / 近 30 天 / 已归档), and load-more pagination;
  // on narrow mobile screens, renders clean expandable glass cards.
  import { untrack } from 'svelte';
  import { backend } from '../lib/backend';
  import { toolColour } from '../lib/colors';
  import { historyCacheRate, historyCost, historySec, historySpeed, historyStatusKind, historyTime, historyTokens } from '../lib/historyFormat';
  import { t } from '../lib/i18n.svelte';
  import { panel } from '../lib/ui.svelte';
  import type { HistoryItem, HistoryPage } from '../lib/types';

  let { desk = false }: { desk?: boolean } = $props();

  const PAGE = 50;

  let items = $state<HistoryItem[]>([]);
  let total = $state(0);
  let archivedCount = $state(0);
  let hasMore = $state(false);
  let sources = $state<HistoryPage['sources']>([]);
  let loading = $state(true);
  let loadingMore = $state(false);
  let opened = $state(new Set<string>());

  let query = $state('');
  let debounced = $state('');
  let source = $state('all');
  let scope = $state<'all' | 'recent' | 'archived'>('all');
  let seq = 0;

  $effect(() => {
    const raw = query;
    const timer = setTimeout(() => { debounced = raw.trim(); }, 180);
    return () => clearTimeout(timer);
  });

  async function load(append = false) {
    const turn = ++seq;
    const offset = append ? items.length : 0;
    if (append) loadingMore = true; else loading = true;
    try {
      const page = await backend.history({ limit: PAGE, offset, source: source === 'all' ? undefined : source, q: debounced || undefined, scope });
      if (turn !== seq) return;
      items = append ? [...items, ...page.items] : page.items;
      total = page.total;
      archivedCount = page.archivedCount;
      hasMore = page.hasMore;
      sources = page.sources;
    } catch {
      if (turn !== seq) return;
      if (!append) { items = []; total = 0; hasMore = false; }
    } finally {
      if (turn === seq) { loading = false; loadingMore = false; }
    }
  }

  $effect(() => {
    void debounced; void source; void scope;
    untrack(() => { void load(false); });
  });

  function toggleRow(id: string) {
    const next = new Set(opened);
    if (next.has(id)) next.delete(id); else next.add(id);
    opened = next;
  }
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
    <div class="chip-bar">
      <button class="chip" class:active={scope === 'all'} onclick={() => (scope = 'all')}>{t('全部记录')}</button>
      <button class="chip" class:active={scope === 'recent'} onclick={() => (scope = 'recent')}>{t('近 30 天')}</button>
      {#if archivedCount > 0 || scope === 'archived'}
        <button class="chip" class:active={scope === 'archived'} onclick={() => (scope = 'archived')}>{t('已归档')}</button>
      {/if}
    </div>
    {#if sources.length > 1}
      <div class="chip-bar">
        <button class="chip" class:active={source === 'all'} onclick={() => (source = 'all')}>{t('全部来源')}</button>
        {#each sources as s (s.id)}
          <button class="chip" class:active={source === s.id} onclick={() => (source = s.id)}>{s.name}</button>
        {/each}
      </div>
    {/if}
    <div class="summary num">
      <span>{t('共 {n} 条', { n: total.toLocaleString('en-US') })}</span>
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
            <th>{t('请求模型')}</th>
            <th>{t('供应商·账号')}</th>
            <th>{t('实际模型')}</th>
            <th class="r">{t('输入')}</th>
            <th class="r">{t('输出')}</th>
            <th class="r">{t('缓存命中率')}</th>
            <th class="r">{t('费用')}</th>
            <th class="r">{t('首字耗时')}</th>
            <th class="r">{t('耗时')}</th>
            <th class="r">{t('速度')}</th>
            <th class="r">{t('状态')}</th>
          </tr>
        </thead>
        <tbody>
          {#each items as row (row.id)}
            {@const statusKind = historyStatusKind(row.status)}
            <tr>
              <td class="num muted nowrap">{historyTime(row.ts)}</td>
              <td class="nowrap">
                <span class="agent-cell">
                  <span class="tool-dot" style:background={toolColour(row.source, panel.dark)} aria-hidden="true"></span>
                  <span>{row.agent || row.toolName}</span>
                </span>
              </td>
              <td class="mono clip" title={row.requestedModel ?? row.model}>{row.requestedModel ?? row.model}</td>
              <td class="provider-cell">
                {#if row.provider || row.account}
                  <div class="provider-main">{[row.provider, row.account].filter(Boolean).join(' · ')}</div>
                  {#if row.auth || row.protocol}
                    <div class="tags">
                      {#if row.auth}<span class="tag">{row.auth}</span>{/if}
                      {#if row.protocol}<span class="tag">{row.protocol}</span>{/if}
                    </div>
                  {/if}
                {:else}
                  <span class="muted">{row.project ?? '—'}</span>
                {/if}
              </td>
              <td class="mono clip" title={row.model}>
                {row.model}
                {#if row.archived}<span class="tag">{t('归档')}</span>{/if}
              </td>
              <td class="r num">{historyTokens(row.input)}</td>
              <td class="r num">{historyTokens(row.output)}</td>
              <td class="r num">{historyCacheRate(row.cacheRate)}</td>
              <td class="r num strong">{historyCost(row.cost)}</td>
              <td class="r num muted">{historySec(row.ttftMs)}</td>
              <td class="r num">{historySec(row.ms)}</td>
              <td class="r num">{historySpeed(row.speed)}</td>
              <td class="r num nowrap">
                {#if row.status != null}
                  <span class="status {statusKind}"><span class="status-dot"></span>{row.status}</span>
                {:else}
                  <span class="muted">—</span>
                {/if}
              </td>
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
              <span class="c-model">{row.model}</span>
              <span class="c-cost num">{historyCost(row.cost)}</span>
            </div>
            <div class="c-line2 num">
              <span>{row.agent || row.toolName}</span>
              <span class="sep">·</span>
              <span>{historyTokens(row.input)} / {historyTokens(row.output)}</span>
              {#if row.ms != null}<span class="sep">·</span><span>{historySec(row.ms)}</span>{/if}
              {#if row.speed != null}<span class="sep">·</span><span>{Math.round(row.speed)} t/s</span>{/if}
              <span class="c-when">{historyTime(row.ts)}</span>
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
                <div class="kv"><span>{t('来源')}</span><span>{[row.auth, row.protocol].filter(Boolean).join(' · ')}</span></div>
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
                <div class="kv"><span>{t('项目')}</span><span>{row.project}</span></div>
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
  .chip-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .chip {
    flex: none; white-space: nowrap; height: 30px; padding: 0 12px; border-radius: 999px; font-size: 12px; color: var(--ink-2);
    background: var(--glass); box-shadow: inset 0 0 0 0.5px var(--glass-edge);
    transition: background-color 0.15s, color 0.15s;
  }
  .chip.active { background: var(--glass-strong); color: var(--ink); font-weight: 600; }
  .summary { margin-left: auto; display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--ink-3); }
  .sep { opacity: 0.5; }
  .empty { margin: 24px 0; text-align: center; font-size: 13px; color: var(--ink-3); }

  .table-wrap {
    overflow-x: auto; border-radius: 20px; background: var(--glass);
    box-shadow: inset 0 0 0 0.5px var(--glass-edge), var(--lift);
  }
  .history-table { width: 100%; border-collapse: collapse; font-size: 12.5px; color: var(--ink); }
  .history-table th {
    padding: 12px 10px; text-align: left; font-size: 11px; font-weight: 600;
    color: var(--ink-3); border-bottom: 0.5px solid var(--glass-edge); white-space: nowrap;
  }
  .history-table td { padding: 10px; border-bottom: 0.5px solid color-mix(in srgb, var(--glass-edge) 60%, transparent); vertical-align: middle; }
  .history-table tbody tr:last-child td { border-bottom: 0; }
  .history-table tbody tr:hover { background: color-mix(in srgb, var(--glass-strong) 45%, transparent); }
  .r { text-align: right !important; }
  .nowrap { white-space: nowrap; }
  .muted { color: var(--ink-2); }
  .strong { font-weight: 600; }
  .mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 11.5px; }
  .clip { max-width: 170px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .agent-cell { display: inline-flex; align-items: center; gap: 7px; font-weight: 500; }
  .tool-dot { flex: none; width: 7px; height: 7px; border-radius: 50%; }
  .provider-cell { max-width: 210px; }
  .provider-main { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; }
  .tags { display: flex; flex-wrap: wrap; gap: 4px; margin-top: 3px; }
  .tag {
    display: inline-block; padding: 1px 6px; border-radius: 5px; font-size: 10px;
    color: var(--ink-2); background: var(--glass-strong); margin-left: 4px;
  }
  .tags .tag { margin-left: 0; }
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
