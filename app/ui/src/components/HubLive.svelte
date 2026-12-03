<script lang="ts">
 import { language, t } from '../lib/i18n.svelte';
 import HubRateChart from './HubRateChart.svelte';
 import HubChartLegend from './HubChartLegend.svelte';
 import { panel } from '../lib/ui.svelte';
 import { summaryColour, toolColour } from '../lib/colors';
 import StageNumber from './StageNumber.svelte';
 import { tokens } from '../lib/format';
 import { toolName, type HubStatus, type Point, type Activity } from '../lib/hubStatus.svelte';
 let {status,device,points,events,part}:{part:'plot'|'list';status:HubStatus;device:string;points:Point[];events:Activity[]}=$props();
 const devices=$derived(status.devices.filter(d=>!device || d.id===device));
 const current=$derived(devices.filter(d=>d.online && d.live==='on' && status.now-d.lastSeen<=3*d.next));
 const rate=$derived(current.reduce((sum,d)=>sum+d.outputRate,0));
 const eligible=$derived(devices.filter(d=>d.online && (d.live==='on'||d.live==='starting')));
 const byDevice=$derived(new Map(devices.map(d=>[d.id,d])));
 const recent=$derived(points.filter(p=>p.t>=status.now-300 && byDevice.has(p.device)));
 // A device reports both its overall rate and (where supported) the rates of individual tools.
 // Keep the overall reading even when the device could only attribute some of it to tools.
 const chart=$derived.by(()=>{
   const samples=new Map<string, Point[]>();
   for(const point of recent){
     const bucket=samples.get(point.device);
     if(bucket) bucket.push(point); else samples.set(point.device,[point]);
   }
   const start=status.now-300;
   const end=current.length ? status.now : recent.reduce((latest,p)=>Math.max(latest,p.t),start);
   const first=recent.reduce((earliest,p)=>Math.min(earliest,p.t),end);
   const times:number[]=[];
   if(recent.length){
     times.push(first);
     for(let t=start+2;t<end;t+=2) if(t>first) times.push(t);
     if(end>first) times.push(end);
   }
   const ids=device ? [...new Set(recent.flatMap(p=>Object.keys(p.tools)))] :
     [...new Set([...eligible.map(d=>d.id),...samples.keys()])];
   const tools=ids.map(id=>({id,name:device?toolName(id):(byDevice.get(id)?.name??id),colour:colour(id),values:times.map(()=>0)}));
   const lines=new Map(tools.map(line=>[line.id,line]));
   const totals=times.map(()=>0);
   for(const [id, points] of samples){
     points.sort((a,b)=>a.t-b.t);
     const stale=3*(byDevice.get(id)?.next??status.heartbeat);
     let at=-1;
     for(const [i,t] of times.entries()){
       while(at+1<points.length && points[at+1].t<=t) at++;
       if(at<0 || t-points[at].t>stale) continue;
       const point=points[at];
       totals[i]+=point.rate;
       if(device) {
         for(const [key,value] of Object.entries(point.tools)) lines.get(key)!.values[i]=value;
       } else lines.get(id)!.values[i]=point.rate;
     }
   }
   return {start,times,totals,tools};
 });
 function colour(id:string){
   if(device) return toolColour(id,panel.dark);
   let hash=0;
   for(const ch of id) hash=(hash*31+ch.charCodeAt(0))>>>0;
   const hue=(Math.imul(hash,137)>>>0)%360;
   return panel.dark ? `hsl(${hue}, 69%, 74%)` : `hsl(${hue}, 56%, 40%)`;
 }
</script>
{#if part === 'plot'}
<section class="plot">
 <p>{current.length?t('实时 · 每 {n} 秒',{n:status.liveInterval}):eligible.length?t('正在连线 {n} 台设备…',{n:eligible.length}):t('暂无可实时查看的设备')}</p>
 {#if eligible.length || recent.length}
 <div class="plot-body"><div class="metric-label">{device ? (devices[0]?.name ?? device)+' · ' : ''}{t('近 5 分钟输出速度')}</div><strong><StageNumber value={current.length ? tokens(rate):'—'}/></strong> <span>Token/s</span>
 {#if chart.tools.length || recent.length}<HubChartLegend items={chart.tools} total={summaryColour(panel.dark)}/>{/if}
 {#key device}<HubRateChart {chart} online={current.length>0} active={current.some(d=>d.state==='working' || d.outputRate>0.5)}/>{/key}
 </div>
 {/if}
</section>
{:else}
<div class="details">
  {#if devices.length}
  <section class="list"><h2>{t('设备列表')}</h2><div class="rows">
    {#each devices as d (d.id)}
      <div class="row"><b>{d.name}</b><span>{!d.online ? t('离线') : d.live==='unsupported' ? t(d.liveReason==='swiftbar'?'SwiftBar 版不支持实时':'版本较旧，不支持实时') : d.live==='off' ? t('这台设备关闭了实时') : d.live==='starting' ? t('正在连线…') : t('{n} 个会话',{n:d.runningSessions})}</span>
        {#if d.live==='on' && d.online}
          <small>{d.activeTools.map(toolName).join(' · ')}</small><span>{tokens(d.outputRate)} Token/s</span>
          <small>{t('今天')} {d.today ? tokens(d.today.tokens) : '—'} Token</small>
        {/if}
      </div>
    {/each}
  </div></section>
  {/if}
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
  .list .row {display:flex;align-items:center;flex-wrap:wrap;gap:6px 12px;justify-content:space-between}
  .rows {padding:2px 15px}.details {display:grid;gap:20px;min-width:0}
  .row,.event {padding:11px 2px;font-size:13px;overflow-wrap:anywhere}
  .row+.row,.event+.event {border-top:1px solid var(--line-faint)}
  .event {display:flex;align-items:baseline;justify-content:space-between;gap:8px}
  .events .rows {max-height:250px;overflow:auto}
  .list b {min-width:0}.metric-label {margin-bottom:4px}
  @media(min-width:760px) {.details:has(.events) {grid-template-columns:minmax(0,1.5fr) minmax(0,1fr)}}
</style>
