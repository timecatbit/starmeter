<script lang="ts">
  import type { HistoryList } from '../lib/historyList.svelte';
  import { t } from '../lib/i18n.svelte';
  import MoreButton from './MoreButton.svelte';

  let { history }: { history: HistoryList } = $props();

  function watchEnd(node: HTMLElement) {
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting && node.isConnected && !history.failed) history.more();
    }, { rootMargin: '0px 0px 120px' });
    observer.observe(node);
    return { destroy: () => observer.disconnect() };
  }
</script>

{#if !history.loading && (history.expanded || history.page.hasMore || history.failed || history.hasNew)}
  {#if history.expanded && history.page.hasMore && !history.loadingMore && !history.failed}
    <div class="sentinel" use:watchEnd></div>
  {/if}
  <div class="footer" class:expanded={history.expanded || history.hasNew}>
    {#if history.failed}
      <span role="status">{t('读取失败')}</span>
      <button type="button" class="retry" onclick={() => history.retry()}>{t('重试')}</button>
    {:else if history.hasNew}
      <button type="button" class="new-records pressable" onclick={() => history.showNew()}>↑ {t('查看新记录')}</button>
    {/if}
    {#if history.expanded || history.page.hasMore}
      <MoreButton kind="records" total={history.page.total} open={history.expanded} stick={false} onclick={() => history.toggle()} />
    {/if}
  </div>
{/if}

<style>
  .sentinel { height: 1px; }
  .footer {
    display: flex;
    justify-content: center;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--ink-2, var(--secondary));
  }
  /* Kept at the bottom while the list runs on. No colour of its own: a solid band showed as a lighter box over the
     night sky and over glass; the rows scrolling under it are blurred instead. */
  .expanded {
    position: sticky;
    bottom: env(safe-area-inset-bottom, 0px);
    z-index: 1;
    padding: 8px 0;
  }
  .expanded::before {
    content: '';
    position: absolute;
    inset: 0;
    z-index: -1;
    -webkit-backdrop-filter: blur(10px);
    backdrop-filter: blur(10px);
    -webkit-mask-image: linear-gradient(transparent, #000 55%);
    mask-image: linear-gradient(transparent, #000 55%);
  }
  .retry { padding: 6px 12px; color: var(--star, var(--accent)); }
  .new-records {
    min-height: 34px;
    padding: 4px 12px;
    text-align: center;
    line-height: 1.25;
    cursor: pointer;
    color: var(--star, var(--accent));
    background: var(--glass-strong, var(--hover));
    box-shadow: inset 0 0 0 0.5px var(--glass-edge, var(--separator));
    border-radius: 999px;
    font-size: 13px;
    font-weight: 600;
  }
  .new-records:active { background: var(--press); }
</style>
