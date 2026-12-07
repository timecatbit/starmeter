import { mount } from 'svelte';
import { onHub } from './lib/backend';
import './app.css';
import './sketch.css';

const target = document.getElementById('app')!;

function showLoadFailure() {
  const hashLang = new URLSearchParams(location.hash.slice(1)).get('l');
  const nav = (navigator.languages?.[0] || navigator.language || '').trim().toLowerCase();
  const en = hashLang ? hashLang === 'en' : !nav.startsWith('zh');
  const wrap = document.createElement('div');
  wrap.style.cssText = 'min-height:100vh;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:14px;padding:24px;text-align:center;font-family:-apple-system,BlinkMacSystemFont,sans-serif;color:inherit';
  const msg = document.createElement('p');
  msg.style.cssText = 'margin:0;font-size:15px;opacity:.85';
  msg.textContent = en ? 'Page failed to load — try refreshing' : '页面没加载完，刷新试试';
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.textContent = en ? 'Refresh' : '刷新';
  btn.style.cssText = 'padding:8px 18px;border-radius:999px;border:1px solid currentColor;background:transparent;color:inherit;font-size:14px;cursor:pointer';
  btn.addEventListener('click', () => location.reload());
  wrap.append(msg, btn);
  target.replaceChildren(wrap);
}

// Separate import sites so the production bundler preloads each entry's own stylesheet.
if (onHub) {
  void import('./components/HubPage.svelte').then(({ default: HubPage }) => mount(HubPage, { target })).catch(showLoadFailure);
} else {
  void import('./App.svelte').then(({ default: App }) => mount(App, { target })).catch(showLoadFailure);
}
