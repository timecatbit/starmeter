import { expect, test, type Page } from '@playwright/test';
import demo from '../ui/fixtures/default.json' with {type:'json'};

async function hub(page: Page) {
  const state={version:1,interval:2,live:false,working:false,down:false,password:false,deviceCount:3,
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
      return route.fulfill({json:{now,devices,heartbeat:10,liveInterval:state.interval,usageVersion:state.version,
        ...(url.searchParams.get('watch')==='1'?{samples:{seq:1,points:[]},events:[]}:{}),hubCanDelete:false,hubAuthProtected:state.password}});
    }
    if(url.pathname.endsWith('/snapshot')){
      const etag='"'+state.version+'"';state.snapshots.push(headers['if-none-match']??null);
      if(headers['if-none-match']===etag)return route.fulfill({status:200,headers:{etag,"x-fixture-not-modified":"1"},body:""});
      return route.fulfill({headers:{etag},json:{...demo.snapshot,dashboard:{...demo.dashboards.today,rangeKey:url.searchParams.get('range')??'today',deviceScope:url.searchParams.get('device')??'all'}}});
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
  await page.locator('.stats-b .card .head').first().click();
  const heading = await page.locator('.shares .panel-head').boundingBox();
  const graphic = await page.locator('.shares .ring-block').boundingBox();
  expect(graphic!.y - heading!.y - heading!.height).toBeLessThan(20);
  await legend.click();
  await expect(legend).toHaveAttribute('aria-pressed','false');
});
