import { expect, test, type Page } from '@playwright/test';
import demo from '../ui/fixtures/default.json' with {type:'json'};

async function hub(page: Page, dashboardOverride = (): Record<string, unknown> => ({})) {
  const state={version:1,interval:2,live:false,working:false,down:false,password:false,deviceCount:3,offlineSince:0,showEvent:false,
    calls:[] as URLSearchParams[],snapshots:[] as (string|null)[],legacyCalls:0};
  // WebKit's request interceptor rejects all 3xx fulfill calls. Restore the empty 304 at the fetch boundary.
  await page.addInitScript(() => {
    const fetch = window.fetch.bind(window);
    window.fetch = async (...args) => {
      const response = await fetch(...args);
      return response.headers.has('x-fixture-not-modified') ? new Response(null, {status:304,headers:response.headers}) : response;
    };
  });
  await page.route('**/api/v1/**',async route=>{
    const url=new URL(route.request().url()), headers=route.request().headers();
    if(state.password && headers['x-starmeter-token']!=='test-password') return route.fulfill({status:401,body:'{}'});
    if(url.pathname.endsWith('/status')){
      state.calls.push(url.searchParams);
      if(state.down)return route.fulfill({status:503,body:'{}'});
      const now=Date.now()/1000;
      const devices=Array.from({length:state.deviceCount},(_,i)=>['Desktop','Legacy','Server'][i] ?? 'Device '+(i+1)).map((name,i)=>({id:name,name,os:'linux',arch:'arm64',version:'6',online:true,lastSeen:now,lastUsage:now,
        state:state.working?'working':'idle',runningSessions:state.working?1:0,activeTools:state.working?['claude']:[],outputRate:42,next:2,
        today:{day:'2026-12-03',tokens:123,costUsd:1,requests:4},live:i===1?'unsupported':state.live?'on':'starting'}));
      if(state.offlineSince){
        for(const device of devices){
          device.online=false;
          device.live='off';
          device.lastSeen=state.offlineSince;
        }
      }
      const initialSamples=state.offlineSince && !url.searchParams.has('since');
      const points=initialSamples ? [{device:'Desktop',t:state.offlineSince-4,rate:20,tools:{claude:20}}] : [];
      return route.fulfill({json:{now,devices,heartbeat:10,liveInterval:state.interval,usageVersion:state.version,
        ...(url.searchParams.get('watch')==='1'?{samples:{seq:1,points},events:state.showEvent ? [{seq:1,t:now,device:"Desktop",name:"Desktop",kind:"online",tools:[]}] : []}:{}),hubCanDelete:false,hubAuthProtected:state.password}});
    }
    if(url.pathname.endsWith('/snapshot')){
      const etag='"'+state.version+'"';state.snapshots.push(headers['if-none-match']??null);
      if(headers['if-none-match']===etag)return route.fulfill({status:200,headers:{etag,"x-fixture-not-modified":"1"},body:""});
      const noUsage = state.deviceCount === 0 ? {providers: [], cards: [], deviceList: []} : {};
      return route.fulfill({headers:{etag},json:{...demo.snapshot,dashboard:{...demo.dashboards.today,...noUsage,...dashboardOverride(),rangeKey:url.searchParams.get('range')??'today',deviceScope:url.searchParams.get('device')??'all'}}});
    }
    state.legacyCalls++;return route.fulfill({status:404});
  });
  await page.route(url=>url.pathname==='/',async route=>{
    const res=await route.fetch();
    await route.fulfill({response:res,body:(await res.text()).replace('<head>','<head><meta name="starmeter-hub" content="1">')});
  });
  return state;
}

test('Devices, status polling, conditional snapshots, scoped live and background pause',async({page})=>{
  const h=await hub(page);
  await page.clock.install();
  await page.goto('/#l=en'); await expect(page.locator('.machine strong')).toHaveText(['Desktop','Legacy','Server']);
  expect(h.calls[0].get('fresh')).toBe('1');
  await expect(page.getByText('Token/s',{exact:true})).toHaveCount(0);
  await expect.poll(()=>h.snapshots.length).toBe(1);
  h.working=true;await page.clock.runFor(5100);
  await expect(page.locator('.machine .activity').first()).toContainText('Claude');expect(h.snapshots).toHaveLength(1);
  h.version++;await page.clock.runFor(5100);await expect.poll(()=>h.snapshots.length).toBe(2);
  await page.locator('.machine').first().click();await expect(page).toHaveURL(/device=Desktop/);
  await page.getByRole('button',{name:'View this device live'}).click();
  await expect(page).toHaveURL(/view=live/);await expect.poll(()=>h.calls.at(-1)?.get('watch')).toBe('1');expect(h.calls.at(-1)?.get('device')).toBe('Desktop');
  h.live=true;await page.clock.runFor(2100);await expect(page.locator('.plot p')).toContainText('2s');
  await page.reload();await expect(page.locator('.plot')).toBeVisible();
  await page.getByRole('button',{name:'Devices',exact:true}).click();
  await expect.poll(()=>h.calls.at(-1)?.get('watch')).toBe('0');
  await page.getByRole('button',{name:'Live',exact:true}).click();
  await expect(page.getByText('Older version · live view unavailable')).toBeVisible();
  await page.evaluate(()=>{Object.defineProperty(document,'hidden',{configurable:true,value:true});document.dispatchEvent(new Event('visibilitychange'));});
  const count=h.calls.length;await page.clock.runFor(6000);expect(h.calls).toHaveLength(count);
  await page.evaluate(()=>{Object.defineProperty(document,'hidden',{configurable:true,value:false});document.dispatchEvent(new Event('visibilitychange'));});
  await expect.poll(()=>h.calls.length).toBeGreaterThan(count);expect(h.calls.at(-1)?.get('fresh')).toBe('1');
  expect(h.legacyCalls).toBe(0);
});

test('returning before the device snapshot arrives restores the fleet chart at the same usage version',async({page})=>{
  const h=await hub(page);
  await page.goto('/#l=en');
  const chart=page.locator('.hero-pane .curve svg.chart');
  await expect(chart).toBeVisible();
  const deviceRequest=page.waitForRequest(req=>{
    const url=new URL(req.url());
    return url.pathname==='/api/v1/snapshot' && url.searchParams.has('device');
  });
  let resume!:()=>void;
  const hold=new Promise<void>(resolve=>{resume=resolve;});
  await page.route('**/api/v1/snapshot?**',async route=>{
    if(!new URL(route.request().url()).searchParams.has('device')) return route.fallback();
    await hold;
    await route.abort().catch(()=>{});
  });
  try {
    await page.locator('.machine').first().click();
    await deviceRequest;
    await page.locator('button.back').click();
    await expect(chart).toBeVisible();
    await expect(page.locator('.hub button.icon[aria-label]').first()).toBeVisible();
    expect(h.snapshots).toHaveLength(2);
  } finally { resume(); }
});

for (const width of [320,768,1440]) {
  test('statistics range and live layout stay usable at '+width,async({page})=>{
    const h=await hub(page);
    h.live=true; h.showEvent=true; h.deviceCount=width===320?9:1;
    await page.setViewportSize({width,height:800});
    await page.goto('/#l=zh');
    const overview=page.locator('.overview-heading select');
    const stats=page.locator('.hub-section-head select');
    await expect(stats.locator('option')).toHaveCount(8);
    for (const key of ['7d','month','all','today']) {
      const response=page.waitForResponse(res=>{
        const url=new URL(res.url());
        return url.pathname==='/api/v1/snapshot' && url.searchParams.get('range')===key;
      });
      await stats.selectOption(key);
      await response;
      await expect(overview).toHaveValue(key);
      await expect(stats).toHaveValue(key);
    }
    await overview.selectOption('24h');
    await expect(stats).toHaveValue('24h');
    await page.locator('nav button').nth(1).click();
    const list=page.locator('.details .list'), events=page.locator('.events');
    await expect(list.locator('.row')).toHaveCount(h.deviceCount);
    await expect(events).toBeVisible();
    const chart=(await page.locator('.plot').boundingBox())!;
    const devices=(await list.boundingBox())!, activity=(await events.boundingBox())!;
    expect(Math.abs(chart.width-devices.width)).toBeLessThan(2);
    expect(Math.abs(chart.width-activity.width)).toBeLessThan(2);
    expect(activity.y).toBeGreaterThan(devices.y+devices.height);
    expect(await page.locator('.hub').evaluate(el=>el.scrollWidth<=innerWidth)).toBe(true);
  });
}

test('offline devices keep their last five minutes of samples without showing a current rate',async({page})=>{
  const h=await hub(page);
  h.deviceCount=1;
  h.offlineSince=Math.floor(Date.now()/1000);
  await page.goto('/#view=live&l=en');
  await expect(page.locator('.plot .legend')).toContainText('Desktop');
  await expect(page.locator('.plot canvas')).toBeVisible();
  await expect(page.locator('.plot strong .number')).toHaveAttribute('data-value','—');
  h.offlineSince-=310;
  await page.reload();
  await expect(page.locator('.details .row').first()).toContainText('Offline');
  await expect(page.locator('.plot canvas')).toHaveCount(0);
});

test('keeps readings on failure, retries and revalidates unchanged statistics',async({page})=>{
 const h=await hub(page);await page.clock.install();await page.goto('/#l=en');
 await expect.poll(()=>h.snapshots.length).toBe(1);h.down=true;await page.clock.runFor(5100);
 await expect(page.getByRole('status')).toContainText('retrying');await expect(page.locator('.machine')).toHaveCount(3);
 h.down=false;await page.clock.runFor(5200);await expect(page.locator('.health.bad')).toHaveCount(0);
 await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
 await expect.poll(()=>h.snapshots.at(-1)).toBe('"1"');
});

for(const lang of ['zh','zh-Hant','en']) for(const width of [360,1200]){
 test('password, disabled live and layout '+lang+' '+width,async({page})=>{
   const h=await hub(page);h.interval=0;h.password=true;await page.setViewportSize({width,height:780});
   await page.goto('/#view=live&l='+lang);
   const mark = page.locator('.login-brand img');
   await expect(mark).toBeVisible();
   await mark.evaluate(async el => { await (el as HTMLImageElement).decode(); });
   await page.locator('input[type=password]').fill('test-password');await page.locator('form button').click();
   await expect(page.locator('.machine')).toHaveCount(3);await expect(page.locator('nav button')).toHaveCount(1);
   const tabName = lang === 'en' ? 'Devices' : lang === 'zh-Hant' ? '設備' : '设备';
   await expect(page.getByRole('button', {name: tabName, exact: true})).toHaveAttribute('aria-pressed', 'true');
   const grid = page.locator('.machines');
   await expect(grid).toHaveCSS('display','grid');
   const columns = await grid.locator('.machine').evaluateAll(cards => new Set(cards.map(card => card.getBoundingClientRect().left)).size);
   const lead = await page.locator('section.lead').boundingBox();
   const fleet = await grid.boundingBox();
   expect(columns).toBe(1);
   expect(fleet!.y).toBeGreaterThan(lead!.y + lead!.height);
   expect(Math.abs(fleet!.width - lead!.width)).toBeLessThan(3);
   await page.emulateMedia({colorScheme:'dark'});
   await expect(page.locator('.stage')).not.toHaveClass(/\blight\b/);
   await page.emulateMedia({colorScheme:'light'});
   await expect(page.locator('.stage')).toHaveClass(/\blight\b/);
   await expect(page.locator('.stats .card').first()).toBeVisible();
   expect(await page.locator('main').evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
   await expect(page).not.toHaveURL(/view=live/);
 });
}

for (const count of [0,1,2,9]) {
 test('full-width chart and one row per device, fleet size '+count, async ({page}) => {
   const state=await hub(page);
   state.deviceCount=count;
   await page.setViewportSize({width:1140,height:800});
   await page.goto('/#l=en');
   await expect(page.locator('.fleet')).toBeVisible();
   await expect(page.locator('.machine')).toHaveCount(count);
   if (count === 0) {
     await expect(page.locator('.machines .empty')).toBeVisible();
     await expect(page.locator('.hero-pane, .hub-stats')).toHaveCount(0);
     return;
   }
   const plot=await page.locator('section.lead').boundingBox();
   const list=await page.locator('.machines').boundingBox();
   expect(list!.y).toBeGreaterThan(plot!.y+plot!.height);
   expect(Math.abs(list!.x-plot!.x)).toBeLessThan(2);
   expect(Math.abs(list!.width-plot!.width)).toBeLessThan(2);
   const rows=await page.locator('.machine').evaluateAll(els=>els.map(el=>({top:el.getBoundingClientRect().top,bottom:el.getBoundingClientRect().bottom})));
   rows.forEach((r,i)=>{if(i)expect(r.top).toBeGreaterThanOrEqual(rows[i-1].bottom-.5);});
 });
}

test('opening model details keeps the tool-share heading close to its ring', async ({page}) => {
  await hub(page);
  await page.setViewportSize({width:1320,height:820});
  await page.goto('/#l=en');
  const legend = page.locator('.shares .entry').first();
  await legend.click();
  await expect(legend).toHaveAttribute('aria-pressed','true');
  await page.locator('.hub-details .card .head').first().click();
  const heading = await page.locator('.shares .panel-head').boundingBox();
  const graphic = await page.locator('.shares .ring-block').boundingBox();
  expect(graphic!.y - heading!.y - heading!.height).toBeLessThan(20);
  await legend.click();
  await expect(legend).toHaveAttribute('aria-pressed','false');
});

test('entering device details from a scrolled fleet opens the page at its heading', async ({page}) => {
  const state = await hub(page);
  state.deviceCount = 16;
  await page.setViewportSize({width: 390, height: 700});
  await page.goto('/');
  const last = page.locator('.machine').last();
  await last.scrollIntoViewIfNeeded();
  expect(await page.locator('.stage .scroll').evaluate(e => e.scrollTop)).toBeGreaterThan(200);
  await last.click();
  await expect(page.locator('.detail')).toBeVisible();
  await expect.poll(() => page.locator('.stage .scroll').evaluate(e => e.scrollTop)).toBe(0);
  await page.locator('.detail button').first().click();
  await expect(page.locator('.plot')).toBeVisible();
  await expect.poll(() => page.locator('.stage .scroll').evaluate(e => e.scrollTop)).toBe(0);
});

for (const width of [320, 768, 1033, 1440]) {
  test('statistics and subscriptions use the entire report width at ' + width, async ({page}) => {
    await hub(page);
    await page.emulateMedia({reducedMotion: 'reduce'});
    await page.setViewportSize({width, height: 820});
    await page.goto('/');
    const cards = page.locator('.hub-details .list');
    const services = page.locator('.hub-services');
    await expect(cards.locator('.card').first()).toBeVisible();
    await expect(services).toBeVisible();
    const chart = (await page.locator('.hub-shares').boundingBox())!;
    const columns = await cards.locator('.card').evaluateAll(items =>
      items.filter(item => Math.abs(item.getBoundingClientRect().top-items[0].getBoundingClientRect().top)<1).length);
    expect(columns).toBe(width === 320 ? 1 : width === 768 ? 2 : 3);
    await cards.locator('.card .head').first().click();
    await expect(cards.locator('.card.open .more')).toBeVisible();
    const details = (await cards.boundingBox())!, plans = (await services.boundingBox())!;
    expect(Math.abs(details.width - chart.width)).toBeLessThan(2);
    expect(Math.abs(plans.width - chart.width)).toBeLessThan(2);
    expect(plans.y).toBeGreaterThanOrEqual(details.y + details.height - 1);
    await expect(cards.locator('.bar').first()).toHaveCSS('height','4px');
  });
}

for (const width of [320,390,768,1033,1440]) {
  test('homepage curves, legend wrapping and tool layout at ' + width, async ({page})=>{
    test.setTimeout(90_000);
    const base=demo.dashboards.today.providers[0];
    let count=0;
    const fleet=await hub(page,()=>({
      providers:Array.from({length:count},(_,i)=>({...base,id:'tool-'+i,
        name:i===0?'EnterpriseAnalyticsToolWithAnUnbrokenDisplayName':`Tool ${i+1}`,available:true,summaryIncluded:true,
        history:demo.dashboards.today.dates.map((_,slot)=>(i+1)*(slot+1))})),
      cards:null,grouping:'tool'
    }));
    fleet.deviceCount=2;
    await page.setViewportSize({width,height:852});
    await page.emulateMedia({reducedMotion:'reduce'});
    for(count of [0,1,2,3,4,5,6,7,8,9,10,12,24]){
      await page.goto('/?tool-count='+count+'#l=en');
      await page.locator('.curve svg.chart').waitFor();
      const legend=page.locator('.hero-pane .legend li');
      await expect(legend).toHaveCount(count ? count+1 : 0);
      await expect(page.locator('.curve svg.chart path[stroke-linejoin]')).toHaveCount(count ? count+1 : 0);
      const cards=page.locator('.hub-details .list .card');
      await expect(cards).toHaveCount(count);
      await expect(page.locator('.machines .machine')).toHaveCount(2);
      const report=await page.locator('.hub').evaluate(root=>{
        const rect=(e:Element)=>e.getBoundingClientRect();
        const items=[...root.querySelectorAll('.hero-pane .legend li,.hub-details .card,.machines .machine,.hub-shares .entry')];
        const rows=new Map<number,number>();
        for(const card of root.querySelectorAll('.hub-details .card')){
          const y=Math.round(rect(card).top);
          rows.set(y,(rows.get(y)??0)+1);
        }
        const overlap=items.some((e,i)=>items.slice(i+1).some(other=>{
          if (e.parentElement!==other.parentElement) return false;
          const a=rect(e),b=rect(other);
          return Math.min(a.bottom,b.bottom)>Math.max(a.top,b.top)+1 && Math.min(a.right,b.right)>Math.max(a.left,b.left)+1;
        }));
        return {
          overlap,
          outside:items.filter(e=>rect(e).left<0 || rect(e).right>innerWidth+1).length,
          rows:[...rows.values()],
          lastEdge:root.querySelector('.hub-details .card:last-of-type')?.getBoundingClientRect().right,
          gridEdge:root.querySelector('.hub-details .list')?.getBoundingClientRect().right,
          machineColumns:new Set([...root.querySelectorAll('.machine')].map(e=>Math.round(rect(e).left))).size
        };
      });
      expect(report.overlap).toBe(false);
      expect(report.outside).toBe(0);
      expect(report.machineColumns).toBe(1);
      expect(report.rows[0]??0).toBe(Math.min(count,width<500?1:width===768||count===4?2:3));
      if(width>768 && count>1) expect(report.rows).not.toContain(1);
      if(width>768 && count) expect(Math.abs(report.lastEdge!-report.gridEdge!)).toBeLessThan(1);
      if (count) {
        await cards.last().locator('.head').click();
        await expect(cards.last().locator('.more')).toBeVisible();
        await page.locator('.hero-pane .curve .chart').first().hover();
        await expect(page.locator('.curve .bubble')).toBeVisible();
      }
    }
  });
}
