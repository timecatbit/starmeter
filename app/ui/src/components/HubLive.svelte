<script lang="ts">
 import { t } from '../lib/i18n.svelte';
 import { monotoneCurve, svgPath } from '../lib/chart';
 import { tokens } from '../lib/format';
 import { toolName, type HubStatus, type Point, type Activity } from '../lib/hubStatus.svelte';
 let {status,device,points,events}:{status:HubStatus;device:string;points:Point[];events:Activity[]}=$props();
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
 function colour(id:string){let hash=0;for(const ch of id)hash=(hash*31+ch.charCodeAt(0))>>>0;return 'hsl('+hash%360+' 72% 73%)';}
</script>
<section class="glass plot">
 <p>{current.length?t('实时 · 每 {n} 秒',{n:status.liveInterval}):eligible.length?t('正在连线 {n} 台设备…',{n:eligible.length}):t('暂无可实时查看的设备')}</p>
 <strong>{current.length ? tokens(rate):'—'}</strong> <span>Token/s</span>
 <svg viewBox="0 0 600 112" preserveAspectRatio="none" role="img" aria-label={t('近 5 分钟输出速度')}>
   {#each [1,55,111] as y}<line x1="0" x2="600" y1={y} y2={y}/>{/each}
   {#each series as s (s.key)}<path stroke={colour(s.key)} d={svgPath(monotoneCurve(s.values.map((v,i)=>[i*4,110-v/max*107])))}/>{/each}
 </svg>
 <div class="legend"><span>−5 min</span>{#each series as s}<span style:color={colour(s.key)}>{s.name}</span>{/each}<span>{t('现在')}</span></div>
</section>
<div class="list glass">{#each devices as d (d.id)}
 <div><b>{d.name}</b><span>{!d.online?t('离线'):d.live==='unsupported'?t(d.liveReason==='swiftbar'?'SwiftBar 版不支持实时':'版本较旧，不支持实时'):d.live==='off'?t('这台设备关闭了实时'):d.live==='starting'?t('正在连线…'):t('{n} 个会话',{n:d.runningSessions})}</span></div>
 {#if d.live==='on' && d.online}<small>{d.activeTools.map(toolName).join(' · ')} · {tokens(d.outputRate)} Token/s · {t('今天')} {d.today ? tokens(d.today.tokens):'—'} Token</small>{/if}
{/each}</div>
{#if events.length}<section class="glass list"><h2>{t('动态')}</h2>{#each events.slice().reverse() as e (e.seq)}
 <div><span>{e.name} · {t(({online:'上线',offline:'离线',working:'开始工作',idle:'空闲'})[e.kind])} {e.tools.map(toolName).join(' · ')}</span><time>{new Date(e.t*1000).toLocaleTimeString()}</time></div>
{/each}</section>{/if}
<style>.plot,.list{padding:20px}.plot p,.plot span,.list small,time{color:var(--ink-2);font-size:13px}.plot strong{font-size:clamp(42px,7vw,70px);font-variant-numeric:tabular-nums}.plot svg{width:100%;height:158px;margin-top:15px}line{stroke:var(--line-faint)}path{stroke-width:2;vector-effect:non-scaling-stroke;fill:none}.legend,.list div{display:flex;gap:12px;justify-content:space-between;flex-wrap:wrap}.list div{padding:9px 0;overflow-wrap:anywhere}.legend{margin-top:6px}.list h2{font-size:16px;margin:0 0 7px}</style>
