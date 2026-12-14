// The panel's web view hears the pointer only while its window is the key one (WebKit tracks the pointer in the key
// window), so a pointer that leaves the panel while another app is in front (a link just opened in the browser, a
// pinned panel beside other work), or a panel hidden under the pointer, never tells it: the button or row the pointer
// was over stays lit (用户：点击状态会保留). WebKit drops mouse moves and exits made up by the host, so the page marks the
// pointer away instead, when the host's always-active tracking area hears it leave and when the panel closes. Every
// :hover rule gives way under the mark (the build adds it, vite.config.ts), and so does a tip waiting to show. The next
// real move or press over the page, which WebKit has hit-tested, takes the mark off.
import { hoverHint } from './ui.svelte';

const MARK = 'pointer-away';

export function pointerAway() {
  document.documentElement.classList.add(MARK);
  hoverHint(null, '');
}

/** Takes the mark off at the next move or press; returns what stops listening. */
export function watchPointer(): () => void {
  const back = () => document.documentElement.classList.remove(MARK);
  const options = { capture: true, passive: true };
  window.addEventListener('pointermove', back, options);
  window.addEventListener('pointerdown', back, options);
  return () => {
    window.removeEventListener('pointermove', back, options);
    window.removeEventListener('pointerdown', back, options);
  };
}
