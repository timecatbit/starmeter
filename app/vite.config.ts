import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { phoneFixtures } from './ui/fixtures/phone-api.mjs';

/** Every :hover rule, the components' and the stylesheets', holds only while the pointer is not marked away
 *  (ui/src/lib/pointerAway.ts): the panel's web view keeps the last button lit when the pointer leaves while another app
 *  is in front. Under :where, the rules keep their specificity. A component's style is rewritten once Svelte has scoped
 *  it (not in its preprocess pass, where the mark would be scoped too). Only the panel ever sets the mark. */
const hoverWhileHere = {
  postcssPlugin: 'hover-while-here',
  prepare(result: { opts: { from?: string } }) {
    if ((result.opts.from ?? '').endsWith('.vite-preprocess.css')) return {};
    return {
      Rule(rule: { selector: string }) {
        if (!rule.selector.includes(':hover') || rule.selector.includes('pointer-away')) return;
        rule.selector = rule.selector.replace(/:hover(?![\w-])/g, ':hover:where(:not(.pointer-away *))');
      },
    };
  },
};

// The panel's web UI. Tauri serves ui/dist in builds and this dev server while developing (with /api/ answered from
// the fixtures, for 在手机上看's page).
export default defineConfig({
  root: 'ui',
  // The Svelte config sits beside this file, one level above the root; the path is relative to the root.
  plugins: [svelte({ configFile: '../svelte.config.js' }), phoneFixtures()],
  css: { postcss: { plugins: [hoverWhileHere] } },
  clearScreen: false,
  // The fixtures and the share picture read the repository's logos (assets/), outside the UI's own folder.
  server: { port: 1420, strictPort: true, fs: { allow: ['..', '../..'] } },
  build: { outDir: 'dist', emptyOutDir: true, target: 'safari16' },
});
