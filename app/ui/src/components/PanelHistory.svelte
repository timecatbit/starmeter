<script lang="ts">
  import ModelEffort from './ModelEffort.svelte';
  // 历史: per-request history inside the 360pt desktop panel (6th tab, beside 实时). Shows 5 rows by default, expands
  // on click for full Magpie/tool details, supports clearly separated 范围 & 来源 segmented filters,
  // keyset cursor pagination (safe when new requests arrive), and live head updates.
  import { onMount, untrack } from 'svelte';
  import { backend } from '../lib/backend';
  import { toolColour } from '../lib/colors';
  import {
    historyCacheRate, historyCost, historySec, historySpeed, historyStatusKind, historyTime, historyTokens,
  } from '../lib/historyFormat';
  import { t } from '../lib/i18n.svelte';
  import { panel } from '../lib/ui.svelte';
  import { HistoryList } from '../lib/historyList.svelte';
  import HistoryMore from './HistoryMore.svelte';

  const history = new HistoryList();
  const { items, total, archivedCount, sources, timeZone } = $derived(history.page);
  let opened = $state(new Set<string>());

  let source = $state('all');
  let scope = $state<'all' | 'recent' | 'archived'>('all');

  onMount(() => {
    const stopSnapshot = backend.onSnapshot(() => { void history.refreshHead(); });
    const timer = setInterval(() => { void history.refreshHead(); }, 4_000);
    return () => {
      stopSnapshot();
      clearInterval(timer);
    };
  });

  $effect(() => {
    void source; void scope;
    untrack(() => history.reset(source, scope));
  });

  function toggleRow(id: string) {
    const next = new Set(opened);
    if (next.has(id)) next.delete(id); else next.add(id);
    opened = next;
  }
</script>

<div class="panel-history">
  <div class="controls">
    <div class="filter-bars">
      <div class="filter-row">
        <span class="filter-label">{t('范围')}</span>
        <div class="seg" role="group" aria-label={t('范围')}>
          <button type="button" class="seg-btn" class:active={scope === 'all'} aria-pressed={scope === 'all'} onclick={() => (scope = 'all')}>{t('全部记录')}</button>
          <button type="button" class="seg-btn" class:active={scope === 'recent'} aria-pressed={scope === 'recent'} onclick={() => (scope = 'recent')}>{t('近 30 天')}</button>
          {#if archivedCount > 0 || scope === 'archived'}
            <button type="button" class="seg-btn" class:active={scope === 'archived'} aria-pressed={scope === 'archived'} onclick={() => (scope = 'archived')}>{t('已归档')}</button>
          {/if}
        </div>
      </div>
      {#if sources.length > 1 || source !== 'all'}
        <div class="filter-row">
          <span class="filter-label">{t('来源')}</span>
          <div class="seg" role="group" aria-label={t('来源')}>
            <button type="button" class="seg-btn" class:active={source === 'all'} aria-pressed={source === 'all'} onclick={() => (source = 'all')}>{t('全部来源')}</button>
            {#each sources as s (s.id)}
              <button type="button" class="seg-btn" class:active={source === s.id} aria-pressed={source === s.id} onclick={() => (source = s.id)}>{s.name}</button>
            {/each}
          </div>
        </div>
      {/if}
    </div>
    <div class="meta num">
      {#if history.showTotal}
        <span>{total === 1 ? t('共 1 条') : t('共 {n} 条', { n: total.toLocaleString('en-US') })}</span>
      {/if}
      {#if history.showArchiveTotal}
        <span class="dot-sep">·</span>
        <span>{t('已归档 {n} 条', { n: archivedCount.toLocaleString('en-US') })}</span>
      {/if}
    </div>
  </div>

  {#if history.loading && !items.length}
    <p class="quiet">{t('正在读取…')}</p>
  {:else if !items.length}
    {#if !history.failed}<p class="quiet">{t('暂无请求记录')}</p>{/if}
  {:else}
    <div class="rows" use:history.trackRows>
      {#each items as row (row.id)}
        {@const open = opened.has(row.id)}
        {@const statusKind = historyStatusKind(row.status)}
        <div class="row" class:open>
          <button class="head" onclick={() => toggleRow(row.id)} aria-expanded={open}>
            <div class="line1">
              <span class="tool-dot" style:background={toolColour(row.source, panel.dark)} aria-hidden="true"></span>
              <span class="model"><ModelEffort model={row.model} effort={row.effort} /></span>
              {#if row.archived}<span class="badge">{t('归档')}</span>{/if}
              <span class="cost num">{historyCost(row.cost)}</span>
              <span class="when num">{historyTime(row.ts, timeZone)}</span>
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
                <div class="kv"><span>{t('通道')}</span><span>{[row.auth, row.protocol].filter(Boolean).join(' · ')}</span></div>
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
                <div class="kv"><span>{t('项目')}</span><span>{row.project === 'ChatGPT 项目' || row.project === 'ChatGPT 对话' ? t(row.project) : row.project}</span></div>
              {/if}
            </div>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
  <HistoryMore {history} />
</div>

<style>
  .panel-history { padding: 4px 12px 6px; display: flex; flex-direction: column; gap: 6px; font-size: 11px; color: var(--label); }
  .controls { display: block; }
  .filter-bars { display: flex; flex-direction: column; gap: 4px; margin-bottom: 4px; }
  .filter-row { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .filter-label { flex: none; font-size: 9.5px; color: var(--tertiary); min-width: 24px; }
  .seg {
    display: inline-flex; align-items: center; gap: 2px; padding: 2px; border-radius: 8px;
    background: var(--hover); max-width: 100%; overflow-x: auto; scrollbar-width: none;
  }
  .seg::-webkit-scrollbar { display: none; }
  .seg-btn {
    flex: none; white-space: nowrap; height: 18px; padding: 0 7px; border-radius: 6px;
    font-size: 10px; color: var(--secondary); background: transparent;
    transition: background-color 0.15s, color 0.15s;
  }
  .seg-btn:hover { color: var(--label); }
  .seg-btn.active {
    background: color-mix(in srgb, var(--label) 12%, var(--panel, transparent));
    color: var(--label); font-weight: 600;
  }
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
