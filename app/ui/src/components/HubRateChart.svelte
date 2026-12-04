<script lang="ts">
  import { type Point } from '../lib/chart';
  import { alpha, summaryColour } from '../lib/colors';
  import { t } from '../lib/i18n.svelte';
  import { rateText } from '../lib/live';
  import { stickyRateCeiling } from '../lib/liveCurve';
  import { drawLines, gridLine, LINE } from '../lib/liveLines';
  import { panel } from '../lib/ui.svelte';

  type Window = { start:number; times:number[]; totals:number[]; tools:{id:string;colour:string;values:number[]}[] };
  let { chart, online, active }: { chart:Window; online:boolean; active:boolean } = $props();
  let canvas:HTMLCanvasElement | undefined = $state();
  let width=$state(0), height=$state(0), scale=$state(1);
  const peak=$derived(Math.max(0,...chart.totals,...chart.tools.map(s=>Math.max(0,...s.values))));
  let ceiling=$state(4);
  let held=4, lowSince:number | null=null;
  $effect(()=>{
    const now=chart.start+300;
    if(active && peak>0.05 && peak*LINE.headroom<held*0.55) lowSince??=now;
    else lowSince=null;
    held=stickyRateCeiling(held,peak,4,active,lowSince===null ? 0 : (now-lowSince)*1000);
    ceiling=held;
  });
  $effect(()=>{
    if (!canvas || width<16 || height<16) return;
    if(canvas.width!==Math.round(width*scale)) canvas.width=Math.round(width*scale);
    if(canvas.height!==Math.round(height*scale)) canvas.height=Math.round(height*scale);
    const ctx=canvas.getContext('2d');
    if (!ctx) return;
    ctx.setTransform(scale,0,0,scale,0,0);
    ctx.clearRect(0,0,width,height);
    const top=9, base=height-8, right=width-LINE.end;
    const dark=panel.dark, ink=getComputedStyle(canvas).color, total=summaryColour(dark);
    for(const fraction of [0.5,1]) gridLine(ctx,base-fraction*(base-top),0,right,ink);
    ctx.strokeStyle=alpha(ink,0.16);
    ctx.beginPath(); ctx.moveTo(0,base); ctx.lineTo(right,base); ctx.stroke();
    if(!chart.times.length) return;
    const points=(values:number[])=>chart.times.map((time,i):Point=>[
      right*(time-chart.start)/300, base-values[i]/ceiling*(base-top)
    ]);
    const {end}=drawLines(ctx,{total:points(chart.totals),tools:chart.tools.map(line=>({
      id:line.id,colour:line.colour,points:points(line.values)
    })),base,plotTop:top,totalColour:total,areaColour:total,dark,still:panel.reduceMotion});
    if(online || chart.times.length===1){
      ctx.fillStyle=alpha(total,0.2);
      ctx.beginPath(); ctx.arc(...end,6,0,Math.PI*2); ctx.fill();
      ctx.fillStyle=total;
      ctx.beginPath(); ctx.arc(...end,LINE.dot,0,Math.PI*2); ctx.fill();
    }
  });
</script>

<svelte:window bind:devicePixelRatio={scale}/>
<div class="rate-chart" role="img" aria-label={t('近 5 分钟输出速度')}>
  <span class="num">{rateText(ceiling)} Token/s</span>
  <canvas bind:this={canvas} bind:clientWidth={width} bind:clientHeight={height} aria-hidden="true"></canvas>
  <div class="axis"><span>{t('{n} 分钟前',{n:5})}</span><span>{t('现在')}</span></div>
</div>

<style>
  .rate-chart { flex: 1; display: flex; flex-direction: column; margin-top: 10px; color: var(--ink-2); font-size: 10px; }
  canvas { display: block; width: 100%; flex: 1; min-height: clamp(140px, 22vh, 220px); max-height: 280px; color: var(--ink); }
  .axis { display: flex; justify-content: space-between; margin-top: 2px; }
</style>
