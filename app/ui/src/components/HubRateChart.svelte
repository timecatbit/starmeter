<script lang="ts">
  // Hub Live's real-time output curve, reusing the pinned panel's shared live-curve math and renderer
  // (`liveCurve.ts` + `liveLines.ts`): smooth flowing real-time scroll, sticky + eased Y-axis ceiling,
  // dark-mode starlight glow, sketch double-drawn stroke, active-wait ripple, and breathing halo tip.
  import { onDestroy, untrack } from 'svelte';
  import { monotoneCurve, tracePath, type Point } from '../lib/chart';
  import { alpha, summaryColour } from '../lib/colors';
  import { t } from '../lib/i18n.svelte';
  import { rateText } from '../lib/live';
  import { easeCeiling, stickyRateCeiling } from '../lib/liveCurve';
  import { drawLines, gridLine, halo, LINE } from '../lib/liveLines';
  import { style } from '../lib/style.svelte';
  import { panel } from '../lib/ui.svelte';

  type LineSeries = { id: string; colour: string; values: number[]; running?: boolean };
  type Window = { start: number; end: number; times: number[]; totals: number[]; tools: LineSeries[] };

  let { chart, online, active }: { chart: Window; online: boolean; active: boolean } = $props();
  let canvas: HTMLCanvasElement | undefined = $state();
  let width = $state(0), height = $state(0), scale = $state(1);

  let targetCeiling = $state(4);
  let held = 4;
  let shownTop = 4;
  let lowStreakMs = 0;
  let lastDrawMs = 0;
  let frame = 0;
  let running = false;
  // Track server clock offset so the live window glides smoothly leftward between 2s Hub status polls.
  let syncedAtMs = Date.now();
  let syncedServerEnd = 0;

  $effect(() => {
    void chart.times;
    void chart.totals;
    void chart.end;
    void online;
    void active;
    untrack(() => {
      syncedAtMs = Date.now();
      syncedServerEnd = chart.end;
      schedule();
    });
  });

  $effect(() => {
    void width;
    void height;
    void scale;
    void panel.dark;
    void style.current;
    void panel.reduceMotion;
    untrack(() => schedule());
  });

  function schedule() {
    if (running || !canvas) return;
    running = true;
    frame = requestAnimationFrame(draw);
  }

  onDestroy(() => {
    cancelAnimationFrame(frame);
    running = false;
  });

  function draw() {
    running = false;
    if (!canvas || width < 16 || height < 16) return;
    const dpr = scale || window.devicePixelRatio || 1;
    if (canvas.width !== Math.round(width * dpr)) canvas.width = Math.round(width * dpr);
    if (canvas.height !== Math.round(height * dpr)) canvas.height = Math.round(height * dpr);
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const nowMs = Date.now();
    const still = panel.reduceMotion;
    const dtMs = lastDrawMs ? Math.min(250, Math.max(0, nowMs - lastDrawMs)) : 33;
    lastDrawMs = nowMs;

    // Advance the right edge smoothly between polls while online (clamped to <= 6s ahead so a stalled poll never runs away).
    const driftSec = online && !still ? Math.min(6, Math.max(0, (nowMs - syncedAtMs) / 1000)) : 0;
    const endSec = (syncedServerEnd || chart.start + 300) + driftSec;
    const startSec = endSec - 300;

    // Compute visible peak strictly within `[startSec, endSec]` and apply the pinned sticky + eased ceiling.
    let visiblePeak = 0;
    for (let i = 0; i < chart.times.length; i++) {
      const ts = chart.times[i];
      if (ts >= startSec && ts <= endSec) {
        if (chart.totals[i] > visiblePeak) visiblePeak = chart.totals[i];
        for (const s of chart.tools) {
          if (s.values[i] > visiblePeak) visiblePeak = s.values[i];
        }
      }
    }
    if (active && visiblePeak > 0.05 && visiblePeak * LINE.headroom < held * 0.55) {
      lowStreakMs += dtMs;
    } else {
      lowStreakMs = 0;
    }
    held = stickyRateCeiling(held, visiblePeak, 4, active, lowStreakMs, dtMs);
    if (targetCeiling !== held) targetCeiling = held;
    shownTop = easeCeiling(shownTop, held, visiblePeak, dtMs, still);

    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const top = 9, base = height - 8, right = width - LINE.end;
    const dark = panel.dark, sketch = style.current === 'sketch';
    const ink = getComputedStyle(canvas).color;
    const areaColour = summaryColour(dark);
    const totalColour = sketch
      ? areaColour
      : dark
        ? 'rgba(240, 245, 255, 0.94)'
        : 'rgba(14, 29, 76, 0.86)';

    for (const fraction of [0.5, 1]) gridLine(ctx, base - fraction * (base - top), 0, right, ink);
    ctx.strokeStyle = alpha(ink, 0.16);
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(0, base + 0.5);
    ctx.lineTo(right, base + 0.5);
    ctx.stroke();

    if (chart.times.length) {
      const xOf = (tSec: number) => right * ((tSec - startSec) / 300);
      const yOf = (v: number) => Math.min(base, Math.max(top, base - (v / shownTop) * (base - top)));
      const visibleIndices: number[] = [];
      for (let i = 0; i < chart.times.length; i++) {
        if (chart.times[i] >= startSec - 6 && chart.times[i] <= endSec) visibleIndices.push(i);
      }
      if (!visibleIndices.length) visibleIndices.push(chart.times.length - 1);

      const toPoints = (values: number[]): Point[] => {
        const pts: Point[] = visibleIndices.map((idx): Point => [xOf(chart.times[idx]), yOf(values[idx] ?? 0)]);
        const lastIdx = visibleIndices.at(-1)!;
        const lastT = chart.times[lastIdx];
        if (online && endSec > lastT) {
          pts.push([xOf(endSec), yOf(values[lastIdx] ?? 0)]);
        }
        return pts;
      };

      const again = sketch
        ? (pts: Point[]) => {
            ctx.save();
            ctx.globalAlpha *= 0.45;
            ctx.lineWidth *= 0.8;
            ctx.beginPath();
            tracePath(ctx, monotoneCurve(pts.map(([px, py]) => [px + 0.8, Math.min(base, py + 0.7)])));
            ctx.stroke();
            ctx.restore();
          }
        : undefined;

      const { end } = drawLines(ctx, {
        total: toPoints(chart.totals),
        tools: chart.tools.map((line) => ({
          id: line.id,
          colour: line.colour,
          points: toPoints(line.values),
          running: !!line.running,
        })),
        base,
        plotTop: top,
        totalColour,
        areaColour,
        dark,
        glow: !sketch && dark ? 'rgba(196, 216, 255, 0.7)' : null,
        again,
        now: nowMs,
        still,
      });

      if (online || chart.times.length === 1) {
        const ring = halo(nowMs, still || !online);
        ctx.fillStyle = alpha(totalColour, ring.strength);
        ctx.beginPath();
        ctx.arc(end[0], end[1], ring.radius, 0, Math.PI * 2);
        ctx.fill();
        ctx.fillStyle = totalColour;
        ctx.beginPath();
        ctx.arc(end[0], end[1], LINE.dot, 0, Math.PI * 2);
        ctx.fill();
      }
      canvas.dataset.end = `${Math.round(end[0] * 10) / 10},${Math.round(end[1] * 10) / 10},${width},${height}`;
      if (sketch) canvas.dataset.hand = 'twice';
      else delete canvas.dataset.hand;
    }

    // Keep animating smoothly while online & active (or easing Y-axis ceiling); stop spinning when offline or reduced motion.
    const ceilingSettling = Math.abs(shownTop - held) >= held * 0.002;
    if (!still && ((online && (active || visiblePeak > 0.05 || chart.tools.some((t) => t.running))) || ceilingSettling)) {
      running = true;
      frame = requestAnimationFrame(draw);
    }
  }
</script>

<svelte:window bind:devicePixelRatio={scale} />
<div class="rate-chart" role="img" aria-label={t('近 5 分钟输出速度')}>
  <span class="num">{rateText(targetCeiling)} Token/s</span>
  <canvas bind:this={canvas} bind:clientWidth={width} bind:clientHeight={height} aria-hidden="true"></canvas>
  <div class="axis"><span>{t('{n} 分钟前', { n: 5 })}</span><span>{t('现在')}</span></div>
</div>

<style>
  .rate-chart { display: flex; flex-direction: column; margin-top: 10px; color: var(--ink-2); font-size: 10px; }
  canvas { display: block; width: 100%; height: clamp(170px, 24vh, 220px); color: var(--ink); }
  .axis { display: flex; justify-content: space-between; margin-top: 4px; }
</style>
