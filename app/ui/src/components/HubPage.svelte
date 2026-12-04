<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { HubReader } from '../lib/hubStatus.svelte';
  import { acceptHashToken, clearHubToken, deleteHubDevice, hasHubToken, setHubToken } from '../lib/hubBackend';
  import { language, chooseLanguage, NAMES, localize, shown, t } from '../lib/i18n.svelte';
  import { legendName,money,tokens } from '../lib/format';
  import { paintEdges } from '../lib/edges';
  import { panel } from '../lib/ui.svelte';
  import PhoneStage from './PhoneStage.svelte';
  import mark from '../../../../assets/starmeter-mark.svg?url';
  import StageNumber from './StageNumber.svelte';
  import type { Dashboard } from '../lib/types';
  import HubDevices from './HubDevices.svelte';
  import HubDevice from './HubDevice.svelte';
  import HubLive from './HubLive.svelte';
  import { summaryProviders } from '../lib/chart';
  import { summaryColour, toolColour } from '../lib/colors';
  import HubChartLegend from './HubChartLegend.svelte';
  import StageChart from './StageChart.svelte';
  import SharePage from './SharePage.svelte';
  import Icon from './Icon.svelte';

  const reader=new HubReader();
  let visible=$state(false), resume=$state(0), seenResume=-1;
  let live=$state(false), device=$state(''), range=$state('today'), group=$state('tool');
  let password=$state(''), sharing=$state(false), problem=$state('');
  const snap=$derived(reader.snapshot ? localize(reader.snapshot):null);
  const data=$derived(snap?.dashboard);
  const rangeOptions=$derived(reader.rangeOptions.map(o=>({...o,label:shown(o.label)})));
  const status=$derived(reader.status);
  const machines=$derived(status?.devices ?? []);
  const selected=$derived(machines.find(d=>d.id===device));
  const scope=$derived(device?machines.filter(d=>d.id===device):machines);
  const showUsage=$derived(!!status && (device ? !!selected :
    machines.length > 0 || !!data?.providers.some(p=>p.available && p.tokens>0)));
  const working = $derived(scope.filter(d => d.online && d.state === 'working').length);
  const waiting: Dashboard = {date:'',dates:[],providers:[],rangeKey:'',rangeLabel:'',chartUnit:'',chartSpan:'',chartStatus:''};
  let width = $state(390);
  const chartHeight = $derived(width >= 1000 ? 170 : width >= 600 ? 154 : 138);
  const trendLegend = $derived(data ? summaryProviders(data).map(p => ({name: legendName(p), colour: toolColour(p.id, panel.dark)})) : []);
  const displayedRange = $derived(data?.rangeKey ?? range);
  const rangeName = $derived(data?.rangeLabel || rangeOptions.find(o => o.action?.[1] === displayedRange)?.label || t('今天'));
  const totals=$derived.by(()=>{
    const selectedStats=data?.deviceList ?? [];
    const amounts=scope.map(d=>{
      const stat=selectedStats.find(row=>row.id===d.id);
      return displayedRange==='today' && d.online && d.today ? d.today : stat ? {tokens:stat.tokens,costUsd:stat.costUsd,requests:stat.requests}:null;
    }).filter(x=>x!==null);
    const sum=(key:'tokens'|'costUsd'|'requests')=> amounts.some(row=>row[key]!=null)
      ? amounts.reduce((v,row)=>v+(row[key]??0),0):null;
    return {tokens:sum('tokens'),cost:sum('costUsd'),requests:sum('requests')??(data?.providers.reduce((n,p)=>n+p.requests,0))};
  });
  function fromHash(){
    acceptHashToken();
    const hash=new URLSearchParams(location.hash.slice(1));
    device=hash.get('device')??''; live=hash.get('view')==='live'; sharing=false; problem='';
  }
  function navigate(nextLive:boolean,id='',replace=false){
    const hash=new URLSearchParams(location.hash.slice(1));
    if(nextLive) hash.set('view','live'); else hash.delete('view');
    if(id)hash.set('device',id);else hash.delete('device');
    history[replace?'replaceState':'pushState'](null,'',location.pathname+location.search+(hash.size?'#'+hash:''));
    fromHash();
  }
  function lang(next:string){
    chooseLanguage(next);
    const hash=new URLSearchParams(location.hash.slice(1));hash.set('l',next);
    history.replaceState(null,'',location.pathname+location.search+'#'+hash);
  }
  function resetAuth(token:string){
    if(token)setHubToken(token);else clearHubToken();
    password=''; reader.status=null; reader.snapshot=null; reader.auth=null; resume++;
  }
  async function remove(){
    if(!selected || !confirm(t('从 Hub 移除设备“{name}”？',{name:selected.name}))) return;
    try {await deleteHubDevice(selected.id); navigate(false); resume++;}
    catch {problem=t('删除设备失败，请确认使用的是上报 Key');}
  }
  $effect(() => {
    document.documentElement.dataset.theme = panel.dark ? 'dark' : 'light';
    if (panel.dark) paintEdges('#1F3A7A', '#050A24', '#0E1D4C');
    else paintEdges('#DCE3FF', '#F7F6FF', '#EEF0FF');
  });
  onMount(()=>{
    fromHash();
    const visibility=()=>{visible=!document.hidden;if(visible)resume++;};
    const route=()=>{fromHash();resume++;};
    visibility(); document.addEventListener('visibilitychange',visibility);window.addEventListener('hashchange',route);
    window.addEventListener('popstate',route);
    return ()=>{document.removeEventListener('visibilitychange',visibility);window.removeEventListener('hashchange',route);window.removeEventListener('popstate',route);};
  });
  $effect(()=>{
    const [v,d,r,g,epoch]=[live,device,range,group,resume] as const;
    if(!visible)return;
    const fresh=seenResume!==epoch; seenResume=epoch;
    return untrack(()=>reader.start(v,d,r,g,fresh));
  });
  $effect(()=>{if(live && status?.liveInterval===0)navigate(false,device,true);});
</script>

{#snippet toolbar()}
  <nav aria-label="Starmeter Hub">
    <button aria-pressed={!live} onclick={() => navigate(false)}>{t('设备')}</button>
    {#if status && status.liveInterval > 0}<button aria-pressed={live} onclick={() => navigate(true,device)}>{t('实时')}</button>{/if}
  </nav>
  {#if status}<span class="health" class:bad={reader.trouble || reader.statsTrouble} role="status">
    <i></i>{#if reader.trouble || reader.statsTrouble}{t('连不上 Hub · 正在重试')}
    {:else}Hub · {machines.filter(d => d.online).length}/{machines.length} {t('在线')}{/if}
  </span>{/if}
  <label class="language" title={t('切换语言')}>
    {language.current === 'en' ? 'EN' : language.current === 'zh-Hant' ? '繁' : '中'}
    <select aria-label={t('切换语言')} value={language.current} onchange={e => lang(e.currentTarget.value)}>
      {#each Object.entries(NAMES) as [key,name]}<option value={key}>{name}</option>{/each}
    </select>
  </label>
  {#if !live && data}<button class="icon" onclick={() => sharing=true} aria-label={t('分享用量图')}><Icon name="square.and.arrow.up" size={18}/></button>{/if}
{/snippet}

{#snippet rangePicker()}
  {#if rangeOptions.length}
    <select class="range-picker" aria-label={t('统计范围')} value={range} onchange={e => range=e.currentTarget.value}>
      {#each rangeOptions as option}
        <option value={option.action?.[1]}>{option.label}</option>
      {/each}
    </select>
  {/if}
{/snippet}

{#snippet headline()}
  {#if device}
    <button class="back" onclick={() => navigate(live)}><Icon name="chevron.left" size={13}/>{t('全部设备')}</button>
  {/if}
  {#if !status}
    <div class="health unavailable" class:bad={reader.trouble} role="status"><i></i>
      {t(reader.trouble ? '连不上 Hub · 正在重试' : '正在获取最新数据…')}
    </div>
  {:else if live && (!device || selected)}
    <HubLive {status} {device} points={reader.points} events={reader.events} part="plot"/>
  {:else if !live && showUsage}
    <div class="readout">
      <div class="overview-heading">
        <div class="kicker"><i class:on={working > 0}></i>{device && selected ? selected.name + ' · ' : ''}{t('{n} 台设备正在用 AI',{n:working})}</div>
        {@render rangePicker()}
      </div>
      <div class="hero-pane">
        <div class="numbers"><div class="primary">
          <div class="unit">{t('{range} · API 估算',{range:rangeName})}</div>
          <div class="figure"><StageNumber value={money(totals.cost)}/></div>
        </div>
        <div class="ticker"><span><b>{totals.tokens === null ? '—' : tokens(totals.tokens)}</b> Token</span>
          <span><b>{totals.requests?.toLocaleString(language.current) ?? '—'}</b> {t('请求')}</span></div>
        </div>
        {#if data}
          {#if trendLegend.length}<HubChartLegend items={trendLegend} total={summaryColour(panel.dark)}/>{/if}
          <div class="curve"><StageChart {data} height={chartHeight} home draw={false}/></div>
        {/if}
      </div>
    </div>
  {/if}
{/snippet}

{#snippet activity()}
  {#if status && device && !selected}
    <p class="unavailable">{t('找不到这台设备')}</p>
  {:else if live && status}
    <HubLive {status} {device} points={reader.points} events={reader.events} part="list"/>
  {:else if status && selected}
    <HubDevice device={selected} live={status.liveInterval>0} admin={status.hubCanDelete} now={status.now} onlive={() => navigate(true,device)} onremove={remove}/>
  {:else if status}
    <section class="fleet"><div class="fleet-head"><h2>{t('设备列表')}</h2><span>{t('全部 {n} 台',{n:machines.length})}</span></div>
      <HubDevices devices={machines} {data} range={displayedRange} now={status.now} choose={id => navigate(false,id)}/>
    </section>
  {/if}
  {#if problem}<p role="alert">{problem}</p>{/if}
{/snippet}

{#snippet footer()}
  <span>{#if reader.fetching && (!device || selected)}{t('正在获取最新数据…')}{:else if status}{t('更新时间')} · {new Date(status.now*1000).toLocaleTimeString(language.current)}{/if}</span>
  {#if status && hasHubToken()}<button onclick={() => resetAuth('')}>{t('退出登录')}</button>{/if}
{/snippet}

<svelte:window bind:innerWidth={width}/>
<main class="hub" class:night={panel.dark}>
  {#if reader.auth !== null}
    <form class="login" onsubmit={e=>{e.preventDefault();if(password.trim())resetAuth(password.trim());}}>
      <div class="login-brand"><span><img src={mark} alt="" width="24" height="24"/>Starmeter Hub</span>
        <select aria-label={t('切换语言')} value={language.current} onchange={e=>lang(e.currentTarget.value)}>
          {#each Object.entries(NAMES) as [key,name]}<option value={key}>{name}</option>{/each}
        </select>
      </div>
      <h1>{t('输入访问密码')}</h1><p>{t('此 Hub 开启了访问密码，请输入密码查看看板。')}</p>
      <input aria-label={t('输入访问密码')} type="password" bind:value={password} autocomplete="current-password" required/>
      <button>{t('登录')}</button>{#if reader.auth}<p role="alert">{t(reader.auth)}</p>{/if}
    </form>
  {:else if sharing && data && snap}
    <div class="share-box"><SharePage dashboard={data} project={snap.project??{name:'Starmeter',url:'https://github.com/timecatbit/starmeter'}} {rangeOptions} onrange={action=>{range=action[1];}} onback={() => sharing=false} onheight={() => {}}/></div>
  {:else}
    <PhoneStage data={data ?? waiting} {rangeOptions} entries={snap?.entries ?? []} grouping={group} reading={!!data && displayedRange !== range} regrouping={!!data?.grouping && data.grouping !== group}
      sections={{toolbar,headline,activity,footer,rangePicker,route:JSON.stringify([device,live]),working:working>0,statistics:showUsage && !!data && !live}}
      onrange={action=>{range=action[1];}} ongroup={key=>{group=key;}} onview={()=>{}} onshare={()=>sharing=true}/>
  {/if}
</main>
<style>
  .hub {position:fixed;inset:0;color-scheme:light;background:radial-gradient(ellipse at 86% 25%,#d7ebf2,transparent 62%),linear-gradient(#dce3ff,#f7f6ff);color:#17264e}
  .hub.night {color-scheme:dark;background:linear-gradient(var(--night-top),var(--night-low));color:#eff4ff}
  nav {display:inline-flex;align-items:center;gap:2px;padding:3px;border-radius:100px;background:var(--glass);box-shadow:inset 0 0 0 .5px var(--glass-edge)}
  nav button,.language,.back,.icon {color:var(--ink-2);font:inherit;cursor:pointer}
  nav button {border-radius:100px;padding:5px 12px;font-size:12px}
  nav button[aria-pressed=true]{background:var(--pill);box-shadow:0 1px 6px var(--pill-glow);color:var(--ink);font-weight:600}
  .health,.kicker,.fleet-head,.ticker,.back,.icon {display:flex;align-items:center}
  .health {gap:6px;color:var(--ink-2);font-size:12px}
  .health i,.kicker i {width:7px;height:7px;border-radius:50%;background:var(--ink-3);flex:none}
  .health.bad {color:var(--warn)} .health.bad i {background:var(--warn)}
  .unavailable { padding:18px; margin:0; box-sizing:border-box; color:var(--ink-2); background:var(--glass); border-radius:16px; }
  .kicker i.on {background:var(--good);box-shadow:0 0 8px color-mix(in srgb,var(--good) 45%,transparent)}
  .language {position:relative;padding:1px 8px;background:var(--glass);border-radius:99px;font-weight:600;font-size:12px}
  .language select {position:absolute;inset:0;width:100%;opacity:0;cursor:pointer}
  .icon {justify-content:center;width:28px;height:28px;border-radius:50%}
  .icon:hover,.back:hover {background:var(--glass)}
  .hub :global(:focus-visible),.language:focus-within {outline:2px solid var(--star);outline-offset:2px}
  .readout {display:flex;flex-direction:column;min-width:0;flex:1}
  .kicker,.fleet-head {min-height:24px;gap:8px;margin:0 2px 10px;color:var(--ink-2);font-size:13px;font-weight:600}
  .fleet-head {justify-content:space-between}.fleet-head h2 {font:inherit;margin:0}
  .fleet-head span {padding:3px 10px;border-radius:99px;background:var(--glass);box-shadow:inset 0 0 0 .5px var(--glass-edge);font-size:12px;color:var(--ink)}
  .hero-pane {min-width:0;flex:1}
  :global(.desk) .hero-pane {padding:22px 26px 16px;border-radius:28px;background:var(--glass);box-shadow:inset 0 0 0 .5px var(--glass-edge),var(--lift)}
  .overview-heading {display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:6px 12px;margin-bottom:10px}
  .overview-heading .kicker {margin:0;overflow-wrap:anywhere}
  .range-picker {min-height:32px;max-width:100%;padding:3px 9px;border:1px solid var(--glass-edge);border-radius:9px;background:var(--glass);color:var(--ink);font:inherit;font-size:13px;cursor:pointer;color-scheme:inherit}
  .range-picker option {color:CanvasText;background:Canvas}
  .numbers {display:flex;align-items:end;flex-wrap:wrap;justify-content:space-between;gap:4px 22px}
  .figure {font:600 clamp(46px,5.8vw,70px)/1.1 var(--rounded);letter-spacing:-.02em;color:var(--ink);filter:drop-shadow(0 0 14px var(--halo))}
  .unit,.ticker {font-size:12px;color:var(--ink-2)}
  .ticker {flex-wrap:wrap;gap:6px 20px;margin:4px 0}.ticker b {font:600 clamp(16px,2vw,23px) var(--rounded);color:var(--ink)}
  .back {gap:4px;padding:3px 7px 3px 0;margin-bottom:5px;border-radius:6px;font-size:13px}
  .share-box {position:absolute;inset:clamp(12px,3vw,32px) max(16px,calc((100% - 980px) / 2));overflow:hidden;
    background:light-dark(#f9faff,#182b52);border-radius:22px;box-shadow:0 12px 40px #111a3819}
  @media (max-width:580px) {.share-box {inset:0;border-radius:0}.numbers {align-items:start;flex-direction:column}}
  .login {margin:clamp(60px,14vh,140px) auto;padding:24px;width:min(360px,calc(100% - 40px));box-sizing:border-box;background:light-dark(#ffffffa8,#233552);border-radius:22px}
  .share-box :global(.sheet) {min-height:clamp(320px,calc(100dvh - 150px),790px);grid-template-columns:minmax(0,1fr) clamp(168px,20vw,232px);align-items:start}
  .share-box :global(.sheet > .stage) {align-self:stretch}
  @media(max-width:580px) {
    .share-box :global(.sheet) {grid-template-columns:minmax(0,1fr);min-height:0}
    .share-box :global(.sheet > .stage) {height:clamp(220px,43dvh,370px)}
  }
  .login-brand img {display:block;flex:none}.night .login-brand img {filter:invert(1)}
  .login-brand span {display:flex;gap:8px;align-items:center}
  .login-brand {display:flex;align-items:center;justify-content:space-between;font:650 18px var(--rounded)}.login h1 {font-size:20px}.login p {font-size:14px}
  .login input {width:100%;box-sizing:border-box;border:1px solid #8995aa;border-radius:8px;padding:8px;color:inherit;background:transparent}
  .login button {display:block;width:100%;margin-top:16px;padding:9px 14px;background:#4452ad;border-radius:9px;color:white}
  :global(.foot) span,:global(.foot) button {font-size:12px;color:var(--ink-2)}
  :global(.foot) button {margin-left:12px;text-decoration:underline;cursor:pointer}
  @media(max-width:580px) {
    .hub :global(header.bar) {flex-wrap:wrap;gap:5px 8px;height:auto;min-height:55px;padding-bottom:6px}
    .hub :global(header.bar .brand) {min-width:115px}
    nav button {padding:5px 9px}.health:not(.unavailable) {order:5;width:100%;padding-left:2px;font-size:11px}
  }
</style>
