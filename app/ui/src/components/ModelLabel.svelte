<script lang="ts">
  import { modelName } from '../lib/format';
  import type { ModelUsage } from '../lib/types';

  let { model, panel = false }: { model: ModelUsage; panel?: boolean } = $props();
</script>

<!-- Keep the price warning inside the name column but outside the text that can be ellipsized. -->
<span class="model-name" class:in-panel={panel}>
  <span class="model-title">{modelName(model.name)}</span>
  {#if model.priceNote}<span class="unpriced">{model.priceNote}</span>{/if}
</span>

<style>
  .model-name {
    min-width: 0;
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 2px 6px;
  }
  /* Clipped across only, so 手绘's taller line box never cuts the tail of a g (sketch.css). */
  .model-title { min-width: 0; white-space: nowrap; overflow: hidden; overflow: clip visible; text-overflow: ellipsis; }
  .model-name:not(.in-panel) { color: var(--ink); }
  .unpriced { overflow-wrap: anywhere; font-size: 10.5px; color: var(--warn); }
  .in-panel { font-size: 11.5px; }
  .in-panel .unpriced { font-size: 9.5px; color: var(--orange); }
</style>
