import { mount } from 'svelte';
import { onHub } from './lib/backend';
import './app.css';
import './sketch.css';

const target = document.getElementById('app')!;
// Separate import sites so the production bundler preloads each entry's own stylesheet.
if (onHub) {
  void import('./components/HubPage.svelte').then(({ default: HubPage }) => mount(HubPage, { target }));
} else {
  void import('./App.svelte').then(({ default: App }) => mount(App, { target }));
}
