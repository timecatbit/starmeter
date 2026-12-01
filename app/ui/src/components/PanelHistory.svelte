<script lang="ts">
  // 历史: per-request history inside the 360pt desktop panel (6th tab, beside 实时). Shows 5 rows by default, expands
  // on click for full Magpie/tool details, supports keyword search, tool filter, archive scope (all / 30d / archived),
  // and progressive load-more / fold-back.
  import { untrack } from 'svelte';
  import { backend, shell } from '../lib/backend';
  import { toolColour } from '../lib/colors';
  import { historyCacheRate, historyCost, historySec, historySpeed, historyStatusKind, historyTime, historyTokens } from '../lib/historyFormat';
  import { t } from '../lib/i18n.svelte';
  import { panel } from '../lib/ui.svelte';
  import type { HistoryItem, HistoryPage } from '../lib/types';
  import MoreButton from './MoreButton.svelte';

  const SHOWN = 5;
  const PAGE = 20;

  let items = $state<HistoryItem[]>([]);
  let total = $state(0);
  let archivedCount = $state(0);
  let hasMore = $state(false);
  let sources = $state<HistoryPage['sources']>([]);
  let loading = $state(true);
  let loadingMore = $state(false);
  let expandedAll = $state(false);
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
    const limit = append ? PAGE : (expandedAll || debounced || source !== 'all' || scope !== 'all' ? PAGE : SHOWN);
    if (append) loadingMore = true; else loading = true;
    try {
      const page = await backend.history({ limit, offset, source: source === 'all' ? undefined : source, q: debounced || undefined, scope });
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

  const shown = $derived(expandedAll || debounced || source !== 'all' || scope !== 'all' ? items : items.slice(0, SHOWN));
  const remaining = $derived(Math.max(0, total - shown.length));
  const filtering = $derived(Boolean(debounced || source !== 'all' || scope !== 'all'));

  function toggleRow(id: string) {
    const next = new Set(opened);
    if (next.has(id)) next.delete(id); else next.add(id);
    opened = next;
  }

  function showMore() {
    if (!expandedAll) {
      expandedAll = true;
      if (items.length < Math.min(total, PAGE)) { void load(true); }
      return;
    }
    if (hasMore) { void load(true); }
  }

  function foldBack() {
    expandedAll = false;
    opened = new Set();
  }
</script>

<div class="panel-history">
  <div class="controls">
    <input
      class="search"
      type="search"
      bind:value={query}
      placeholder={t('搜索模型、供应商、项目…')}
      aria-label={t('搜索模型、供应商、项目…')}
      onfocus={() => shell.typing(true)}
      onblur={() => shell.typing(false)}
    />
    <div class="filter-bars">
      <div class="chips" role="group" aria-label={t('请求记录')}>
        <button class="chip" class:active={scope === 'all'} onclick={() => (scope = 'all')}>{t('全部记录')}</button>
        <button class="chip" class:active={scope === 'recent'} onclick={() => (scope = 'recent')}>{t('近 30 天')}</button>
        {#if archivedCount > 0 || scope === 'archived'}
          <button class="chip" class:active={scope === 'archived'} onclick={() => (scope = 'archived')}>{t('已归档')}</button>
        {/if}
      </div>
      {#if sources.length > 1}
        <div class="chips sources">
          <button class="chip" class:active={source === 'all'} onclick={() => (source = 'all')}>{t('全部来源')}</button>
          {#each sources as s (s.id)}
            <button class="chip" class:active={source === s.id} onclick={() => (source = s.id)}>{s.name}</button>
          {/each}
        </div>
      {/if}
    </div>
    <div class="meta num">
      <span>{t('共 {n} 条', { n: total.toLocaleString('en-US') })}</span>
      {#if archivedCount > 0}
        <span class="dot-sep">·</span>
        <span>{t('已归档 {n} 条', { n: archivedCount.toLocaleString('en-US') })}</span>
      {/if}
    </div>
  </div>

  {#if loading && !items.length}
    <p class="quiet">{t('正在读取…')}</p>
  {:else if !shown.length}
    <p class="quiet">{t('暂无请求记录')}</p>
  {:else}
    <div class="rows">
      {#each shown as row (row.id)}
        {@const open = opened.has(row.id)}
        {@const statusKind = historyStatusKind(row.status)}
        <div class="row" class:open>
          <button class="head" onclick={() => toggleRow(row.id)} aria-expanded={open}>
            <div class="line1">
              <span class="tool-dot" style:background={toolColour(row.source, panel.dark)} aria-hidden="true"></span>
              <span class="model">{row.model}</span>
              {#if row.archived}<span class="badge">{t('归档')}</span>{/if}
              <span class="cost num">{historyCost(row.cost)}</span>
              <span class="when num">{historyTime(row.ts)}</span>
            </div>
            <div class="line2 num">
              <span class="agent">{row.agent || row.toolName}</span>
              <span class="sep">·</span>
              <span>{historyTokens(row.input)} / {historyTokens(row.output)}</span>
              {#if row.cacheRate != null}
                <span class="sep">·</span>
                <span>{historyCacheRate(row.cacheRate)}</span>
              {/if}
              {#if row.ms != null}
                <span class="sep">·</span>
                <span>{historySec(row.ms)}</span>
              {/if}
              {#if row.speed != null}
                <span class="sep">·</span>
                <span>{Math.round(row.speed)} t/s</span>
              {/if}
              {#if row.status != null}
                <span class="status {statusKind}"><span class="status-dot"></span>{row.status}</span>
              {/if}
            </div>
          </button>
          {#if open}
            <div class="detail num">
              {#if row.requestedModel && row.requestedModel !== row.model}
                <div class="kv"><span>{t('请求模型')}</span><span>{row.requestedModel}</span></div>
              {/if}
              {#if row.provider || row.account}
                <div class="kv"><span>{t('供应商·账号')}</span><span>{[row.provider, row.account].filter(Boolean).join(' · ')}</span></div>
              {/if}
              {#if row.auth || row.protocol}
                <div class="kv"><span>{t('来源')}</span><span>{[row.auth, row.protocol].filter(Boolean).join(' · ')}</span></div>
              {/if}
              <div class="kv"><span>{t('输入')} / {t('输出')}</span><span>{historyTokens(row.input)} / {historyTokens(row.output)}</span></div>
              {#if row.cacheRate != null}
                <div class="kv"><span>{t('缓存命中率')}</span><span>{historyCacheRate(row.cacheRate)}</span></div>
              {/if}
              {#if row.ttftMs != null}
                <div class="kv"><span>{t('首字耗时')}</span><span>{historySec(row.ttftMs)}</span></div>
              {/if}
              {#if row.ms != null}
                <div class="kv"><span>{t('耗时')}</span><span>{historySec(row.ms)}</span></div>
              {/if}
              {#if row.speed != null}
                <div class="kv"><span>{t('速度')}</span><span>{historySpeed(row.speed)}</span></div>
              {/if}
              {#if row.project}
                <div class="kv"><span>{t('项目')}</span><span>{row.project}</span></div>
              {/if}
            </div>
          {/if}
        </div>
      {/each}
    </div>
    {#if remaining > 0}
      <MoreButton open={false} label={loadingMore ? t('正在读取…') : t('查看更多 {n} 条记录', { n: remaining })} onclick={showMore} />
    {:else if expandedAll && !filtering && total > SHOWN}
      <MoreButton open={true} label={t('收起')} onclick={foldBack} />
    {/if}
  {/if}
</div>

<style>
  .panel-history { padding: 4px 12px 6px; display: flex; flex-direction: column; gap: 6px; font-size: 11px; color: var(--label); }
  .controls { display: block; }
  .search {
    display: block; width: 100%; box-sizing: border-box; height: 24px; padding: 0 8px; border-radius: 7px;
    border: 0.5px solid var(--separator); background: var(--hover); color: var(--label);
    font-size: 11px; outline: none; margin-bottom: 5px;
  }
  .search:focus { border-color: var(--accent); }
  .filter-bars { display: block; }
  .chips { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; width: 100%; margin-bottom: 4px; }
  .chip {
    flex: none; white-space: nowrap; height: 20px; padding: 0 7px; border-radius: 10px; font-size: 10px; color: var(--secondary);
    background: transparent; transition: background-color 0.15s, color 0.15s;
  }
  .chip:hover { background: var(--hover); }
  .chip.active { background: color-mix(in srgb, var(--label) 11%, transparent); color: var(--label); font-weight: 600; }
  .meta { display: flex; align-items: center; gap: 5px; font-size: 10px; color: var(--tertiary); padding: 0 2px; }
  .dot-sep { opacity: 0.6; }
  .quiet { margin: 8px 0; font-size: 11px; color: var(--tertiary); text-align: center; }
  .rows { display: flex; flex-direction: column; }
  .row { border-bottom: 0.5px solid var(--separator); }
  .row:last-child { border-bottom: 0; }
  .head { width: 100%; text-align: left; padding: 5px 2px; display: flex; flex-direction: column; gap: 2px; border-radius: 6px; }
  .head:hover { background: var(--hover); }
  .line1 { display: flex; align-items: center; gap: 5px; min-width: 0; }
  .tool-dot { flex: none; width: 6px; height: 6px; border-radius: 50%; }
  .model { flex: 1; min-width: 0; font-size: 11.5px; font-weight: 600; color: var(--label); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .badge { flex: none; padding: 0 4px; height: 14px; line-height: 14px; border-radius: 4px; font-size: 9px; color: var(--secondary); background: var(--hover); }
  .cost { flex: none; font-size: 11px; font-weight: 600; color: var(--label); }
  .when { flex: none; font-size: 10px; color: var(--tertiary); }
  .line2 { display: flex; align-items: center; gap: 4px; padding-left: 11px; font-size: 10px; color: var(--secondary); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .agent { max-width: 96px; overflow: hidden; text-overflow: ellipsis; }
  .sep { opacity: 0.45; }
  .status { margin-left: auto; display: inline-flex; align-items: center; gap: 3px; font-size: 10px; }
  .status-dot { width: 5px; height: 5px; border-radius: 50%; background: var(--tertiary); }
  .status.ok .status-dot { background: var(--green); }
  .status.warn .status-dot { background: var(--orange); }
  .status.err .status-dot { background: var(--red); }
  .detail {
    margin: 2px 0 6px 11px; padding: 6px 8px; border-radius: 8px; background: var(--hover);
    display: flex; flex-direction: column; gap: 3px; font-size: 10.5px;
  }
  .kv { display: flex; justify-content: space-between; gap: 8px; }
  .kv span:first-child { color: var(--tertiary); flex: none; }
  .kv span:last-child { color: var(--label); text-align: right; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
