<script lang="ts">
  // A device's today on the overview: the trend chart's curve in small, its hours on a day's width (midnight at the
  // left, the end of the day at the right) up to the hour under way, a soft area under it and a dot where it ends.
  import { alpha, summaryColour } from '../lib/colors';
  import { monotoneCurve, svgPath } from '../lib/chart';
  import { panel } from '../lib/ui.svelte';

  let { hours, label, height = 26 }: { hours: number[]; label: string; height?: number } = $props();

  let width = $state(0);
  /** Its gradient's id, one per curve on the page. */
  const uid = $props.id();
  const id = `spark-${uid}`;
  const colour = $derived(summaryColour(panel.dark));
  const pad = 3;
  /** An hour the Hub couldn't count (null, not a number, below zero) is an hour of nothing: one doesn't flatten the
   *  whole curve (a NaN peak) or draw it under the base line. */
  const counted = $derived(hours.map((v) => (typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : 0)));
  const peak = $derived(Math.max(0, ...counted));
  const points = $derived.by((): [number, number][] => {
    if (width <= 0 || counted.length === 0) return [];
    const span = width - pad * 2, rise = height - pad * 2 - 1;
    return counted.map((v, i) => [pad + (i / 23) * span, height - pad - (peak > 0 ? (v / peak) * rise : 0)]);
  });
  const line = $derived(points.length > 1 ? svgPath(monotoneCurve(points)) : '');
  const last = $derived(points[points.length - 1]);
  const area = $derived(line && last ? `${line}L${last[0]},${height - pad}L${points[0][0]},${height - pad}Z` : '');
</script>

<span class="spark" bind:clientWidth={width} style:height="{height}px" role="img" aria-label={label} title={label}>
  {#if width > 0 && points.length}
    <svg {width} {height} aria-hidden="true">
      <defs>
        <linearGradient id="{id}-fill" x1="0" y1="0" x2="0" y2={height} gradientUnits="userSpaceOnUse">
          <stop offset="0" stop-color={alpha(colour, panel.dark ? 0.4 : 0.28)} />
          <stop offset="1" stop-color={alpha(colour, 0)} />
        </linearGradient>
      </defs>
      <line class="base" x1={pad} x2={width - pad} y1={height - pad + 0.5} y2={height - pad + 0.5} />
      {#if peak > 0 && line}
        <path d={area} fill="url(#{id}-fill)" />
        <path class="line" d={line} stroke={colour} />
      {/if}
      {#if last}
        <circle cx={last[0]} cy={last[1]} r="2.6" fill={peak > 0 ? colour : 'var(--ink-3)'} />
      {/if}
    </svg>
  {/if}
</span>

<style>
  .spark {
    display: block;
    width: 100%;
    min-width: 0;
  }
  svg { display: block; overflow: visible; }
  .base { stroke: var(--line-faint); stroke-width: 1; stroke-dasharray: 2 3; }
  .line { fill: none; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
</style>
