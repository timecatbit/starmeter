<script lang="ts">
 import type { Device } from '../lib/hubStatus.svelte';
 import {language,t} from '../lib/i18n.svelte';
 let {device,live,admin,now,onlive,onremove}: {device:Device;live:boolean;admin:boolean;now:number;onlive:()=>void;onremove:()=>void}=$props();
</script>
<section class="detail">
 <div><h2>{device.name}</h2><small>{[device.os==='macos'?'macOS':device.os,device.arch,device.version && 'v'+device.version, t(device.online?'在线':'离线')].filter(Boolean).join(' · ')}</small>
 <p>{t('最后上传')} · {device.lastUsage ? new Date(device.lastUsage*1000).toLocaleString(language.current):'—'}</p></div>
 <div>{#if live}<button onclick={onlive}>{t('查看设备实时状态')}</button>{/if}
 {#if admin}<button onclick={onremove}>{t('移除设备')}</button>
 {#if now-device.lastSeen>30*86400}<small>{t('已离线超过 30 天')}</small>{/if}{/if}</div>
</section>
<style>.detail{background:var(--glass);box-shadow:inset 0 0 0 .5px var(--glass-edge),var(--lift);border-radius:20px;padding:20px;display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px}.detail h2{margin:0 0 4px;overflow-wrap:anywhere}.detail small,.detail p{color:var(--ink-2);font-size:13px}.detail button{cursor:pointer;color:var(--ink);margin:4px;padding:7px 12px;border-radius:10px;background:var(--pill)}</style>
