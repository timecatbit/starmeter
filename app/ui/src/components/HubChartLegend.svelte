<script lang="ts">
  import { t } from '../lib/i18n.svelte';
  let { total, items }: { total: string; items: { name: string; colour: string }[] } = $props();
</script>

<ul class="legend">
  <li><i class="total" style:background={total}></i>{t('总量')}</li>
  {#each items as item}
    <li><i style:background={item.colour}></i><span>{item.name}</span></li>
  {/each}
</ul>

<style>
  .legend { display:flex; flex-wrap:wrap; align-items:baseline; gap:6px 20px; margin:12px 0 4px; padding:0; list-style:none; }
  li { display:flex; align-items:center; gap:6px; min-width:0; max-width:100%; font-size:11px; line-height:1.35; color:var(--ink-2); }
  li span { min-width:0; overflow-wrap:anywhere; }
  i { width:12px; height:2px; flex:none; border-radius:2px; }
  .total { height:3px; }
</style>
