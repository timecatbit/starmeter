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

{#if !history.loading && (history.expanded || history.page.hasMore || history.failed)}
  {#if history.expanded && history.page.hasMore && !history.loadingMore && !history.failed}
    <div class="sentinel" use:watchEnd></div>
  {/if}
  <div class="footer" class:expanded={history.expanded}>
    {#if history.failed}
      <span role="status">{t('读取失败')}</span>
      <button type="button" class="retry" onclick={() => history.retry()}>{t('重试')}</button>
    {/if}
    {#if history.expanded || history.page.hasMore}
      <MoreButton kind="records" total={history.page.total} open={history.expanded} onclick={() => history.toggle()} />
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
  .footer :global(.more) { margin-inline: 0; }
  .expanded {
    position: sticky;
    bottom: 0;
    z-index: 1;
    padding: 8px 0;
    background: linear-gradient(transparent, var(--bubble, var(--solid)) 16%);
  }
  .retry { padding: 6px 12px; color: var(--star, var(--accent)); }
</style>
