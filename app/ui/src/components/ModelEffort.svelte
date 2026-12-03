<script lang="ts">
  import { t } from '../lib/i18n.svelte';
  let { model, effort }: { model: string; effort?: string | null } = $props();
</script>

<span class="pair">
  <span class="name">{model}</span>
  {#if effort}
    <span class="effort" title={t('推理强度') + ' · ' + effort}><span class="sr-only">{t('推理强度')} </span>{effort}</span>
  {/if}
</span>

<style>
  .pair { display: inline-flex; align-items: baseline; gap: .4em; max-width: 100%; vertical-align: bottom; }
  .name { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .effort { flex: none; font-size: .86em; font-weight: 500; padding: 0 .35em; border-radius: .35em; background: color-mix(in srgb, currentColor 8%, transparent); }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
</style>
