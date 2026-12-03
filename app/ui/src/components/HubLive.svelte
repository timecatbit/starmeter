<script lang="ts">
 import { language, t } from '../lib/i18n.svelte';
 import { monotoneCurve, svgPath } from '../lib/chart';
 import { panel } from '../lib/ui.svelte';
 import { toolColour } from '../lib/colors';
 import StageNumber from './StageNumber.svelte';
 import { tokens } from '../lib/format';
 import { toolName, type HubStatus, type Point, type Activity } from '../lib/hubStatus.svelte';
 let {status,device,points,events,part}:{part:'plot'|'list';status:HubStatus;device:string;points:Point[];events:Activity[]}=$props();
 const devices=$derived(status.devices.filter(d=>!device || d.id===device));
 const current=$derived(devices.filter(d=>d.online && d.live==='on' && status.now-d.lastSeen<=3*d.next));
 const rate=$derived(current.reduce((sum,d)=>sum+d.outputRate,0));
 const eligible=$derived(devices.filter(d=>d.online && (d.live==='on'||d.live==='starting')));
 const series=$derived.by(()=>{
   const grouped=new Map<string,{t:number;rate:number}[]>();
   const byDevice=new Map(devices.map(d=>[d.id,d]));
   const keys=device ? [...new Set(points.flatMap(p=>Object.keys(p.tools)))]:devices.filter(d=>d.live==='on'||d.live==='starting').map(d=>d.id);
   for(const key of keys) grouped.set(key,[]);
   for(const p of points){
     if(!byDevice.has(p.device))continue;
     if(device) for(const key of keys) grouped.get(key)!.push({t:p.t,rate:p.tools[key]??0});
     else grouped.get(p.device)?.push({t:p.t,rate:p.rate});
   }
   const lines=[...grouped].map(([key,samples])=>{
     let i=-1;
     const stale=3*(byDevice.get(device||key)?.next??status.heartbeat);
     const values=Array.from({length:151},(_,n)=>{
       const moment=status.now-300+n*2;
       while(i+1<samples.length && samples[i+1].t<=moment)i++;
       return i>=0 && moment-samples[i].t<=stale?samples[i].rate:0;
     });
     return {key,name:device?toolName(key):(byDevice.get(key)?.name??key),values};
   });
   return lines;
 });
 const max=$derived(Math.max(1,...series.map(s=>Math.max(...s.values))));
 function colour(id:string){let hash=0;for(const ch of id)hash=(hash*31+ch.charCodeAt(0))>>>0;return device ? toolColour(id,panel.dark) : 'hsl('+((Math.imul(hash,137)>>>0)%360)+(panel.dark?' 69% 74%)':' 56% 40%)');}
</script>
{#if part === 'plot'}
<section class="plot">
 <p>{current.length?t('实时 · 每 {n} 秒',{n:status.liveInterval}):eligible.length?t('正在连线 {n} 台设备…',{n:eligible.length}):t('暂无可实时查看的设备')}</p>
 <div class="plot-body"><div class="metric-label">{device ? (devices[0]?.name ?? device)+' · ' : ''}{t('近 5 分钟输出速度')}</div><strong><StageNumber value={current.length ? tokens(rate):'—'}/></strong> <span>Token/s</span>
 <svg viewBox="0 0 600 112" preserveAspectRatio="none" role="img" aria-label={t('近 5 分钟输出速度')}>
   {#each [1,55,111] as y}<line x1="0" x2="600" y1={y} y2={y}/>{/each}
   {#each series as s (s.key)}<path stroke={colour(s.key)} d={svgPath(monotoneCurve(s.values.map((v,i)=>[i*4,110-v/max*107])))}/>{/each}
 </svg>
 <div class="axis"><span>−5 min</span><span>{t('现在')}</span></div>
 <div class="legend">{#each series as s}<span><i style:background={colour(s.key)}></i>{s.name}</span>{/each}</div></div>
</section>
{:else}
<div class="details">
  <section class="list"><h2>{t('设备列表')}</h2><div class="rows">
    {#each devices as d (d.id)}
      <div class="row"><b>{d.name}</b><span>{!d.online ? t('离线') : d.live==='unsupported' ? t(d.liveReason==='swiftbar'?'SwiftBar 版不支持实时':'版本较旧，不支持实时') : d.live==='off' ? t('这台设备关闭了实时') : d.live==='starting' ? t('正在连线…') : t('{n} 个会话',{n:d.runningSessions})}</span>
        {#if d.live==='on' && d.online}
          <small>{d.activeTools.map(toolName).join(' · ')}</small><span>{tokens(d.outputRate)} Token/s</span>
          <small>{t('今天')} {d.today ? tokens(d.today.tokens) : '—'} Token</small>
        {/if}
      </div>
    {:else}<div class="row">{t('暂无可实时查看的设备')}</div>{/each}
  </div></section>
  {#if events.length}
    <section class="events"><h2>{t('动态')}</h2><div class="rows">
      {#each events.slice().reverse() as e (e.seq)}
        <div class="event"><span>{e.name} · {t(({online:'上线',offline:'离线',working:'开始工作',idle:'空闲'})[e.kind])} {e.tools.map(toolName).join(' · ')}</span><time>{new Date(e.t*1000).toLocaleTimeString(language.current)}</time></div>
      {/each}
    </div></section>
  {/if}
</div>
{/if}
<style>
  .plot p,.details h2 {display:flex;align-items:center;min-height:24px;margin:0 2px 10px;font-size:13px;font-weight:600;color:var(--ink-2)}
  .plot-body,.rows {background:var(--glass);border-radius:18px;box-shadow:inset 0 0 0 .5px var(--glass-edge)}
  .plot-body {padding:20px 24px 16px;border-radius:28px;box-shadow:inset 0 0 0 .5px var(--glass-edge),var(--lift)}
  .plot strong {font:600 clamp(46px,5.8vw,70px)/1.1 var(--rounded);letter-spacing:-.02em}
  .plot span,.metric-label,.list small,time {color:var(--ink-2);font-size:12px}
  .plot svg {display:block;width:100%;height:clamp(130px,20vh,180px);margin-top:16px}
  line {stroke:var(--line-faint);stroke-dasharray:2 4}
  path {stroke-width:2;vector-effect:non-scaling-stroke;fill:none}
  .axis,.legend,.list .row {display:flex;align-items:center;flex-wrap:wrap;gap:6px 12px}
  .axis,.list .row {justify-content:space-between}
  .legend {margin-top:12px}.legend span{display:flex;align-items:center;gap:5px}
  .legend i {width:10px;height:3px;border-radius:2px}
  .rows {padding:2px 15px}.details {display:grid;gap:20px;min-width:0}
  .row,.event {padding:11px 2px;font-size:13px;overflow-wrap:anywhere}
  .row+.row,.event+.event {border-top:1px solid var(--line-faint)}
  .event {display:flex;align-items:baseline;justify-content:space-between;gap:8px}
  .events .rows {max-height:250px;overflow:auto}
  .list b {min-width:0}.metric-label {margin-bottom:4px}
  @media(min-width:760px) {.details:has(.events) {grid-template-columns:minmax(0,1.5fr) minmax(0,1fr)}}
</style>
