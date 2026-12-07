// Shared web appearance preferences for PhoneStage (both LAN single-device view and Starmeter Hub):
// - theme: 'auto' (follow computer snapshot on LAN, or default midnight dark on Hub) | 'dark' | 'light' | 'sketch'
//   (dotted paper) | 'sketch-dark' (the blackboard, UX-18)
// - drift: whether floating ambient particles (StageDrift) are shown
// - language: 'auto' (follow computer `&l=` on LAN) | 'zh' | 'zh-Hant' | 'en'
import { applyStageLanguage, computerLanguage, type Language } from './i18n.svelte';
import { chooseStyle, initialLookStyle } from './style.svelte';
import { panel } from './ui.svelte';

export type StageThemeChoice = 'auto' | 'dark' | 'light' | 'sketch' | 'sketch-dark';
export type StageLanguageChoice = 'auto' | Language;

const THEME_KEY = 'starmeter.stage.theme';
const DRIFT_KEY = 'starmeter.stage.drift';
const LANG_KEY = 'starmeter.stage.lang';

function readTheme(): StageThemeChoice {
  try {
    const raw = localStorage.getItem(THEME_KEY);
    if (raw === 'dark' || raw === 'light' || raw === 'sketch' || raw === 'sketch-dark') return raw;
  } catch {}
  return 'auto';
}

function readDrift(): boolean {
  try {
    return localStorage.getItem(DRIFT_KEY) !== '0';
  } catch {}
  return true;
}

function readLanguage(): StageLanguageChoice {
  try {
    const raw = localStorage.getItem(LANG_KEY);
    if (raw === 'zh' || raw === 'zh-Hant' || raw === 'en') return raw;
  } catch {}
  return 'auto';
}

export const stageLook = $state<{ theme: StageThemeChoice; drift: boolean; language: StageLanguageChoice }>({
  theme: readTheme(),
  drift: readDrift(),
  language: readLanguage(),
});

/** Choose the web view's appearance: 跟随设备 (auto), 深色, 浅色 or 手绘. Applied immediately and persisted in this browser. */
export function setStageTheme(next: StageThemeChoice) {
  stageLook.theme = next;
  try {
    if (next === 'auto') localStorage.removeItem(THEME_KEY);
    else localStorage.setItem(THEME_KEY, next);
  } catch {}
  if (next === 'auto') chooseStyle(initialLookStyle());
  else applyStageTheme(next);
}

/** Apply an explicit web theme choice to panel.theme, document dataset and sketch style. */
export function applyStageTheme(choice: 'dark' | 'light' | 'sketch' | 'sketch-dark') {
  if (choice === 'sketch' || choice === 'sketch-dark') {
    const theme = choice === 'sketch' ? 'light' : 'dark';
    panel.theme = theme;
    if (typeof document !== 'undefined') document.documentElement.dataset.theme = theme;
    chooseStyle('sketch');
  } else {
    panel.theme = choice;
    if (typeof document !== 'undefined') document.documentElement.dataset.theme = choice;
    chooseStyle('standard');
  }
}

/** Toggle floating sky particles (漂浮物) on or off and persist in this browser. */
export function setStageDrift(on: boolean) {
  stageLook.drift = on;
  try { localStorage.setItem(DRIFT_KEY, on ? '1' : '0'); } catch {}
}

/** Choose the web view's language: 跟随设备 (auto, computer's `&l=`), 简体中文, 繁體中文 or English. */
export function setStageLanguage(next: StageLanguageChoice) {
  stageLook.language = next;
  try {
    if (next === 'auto') localStorage.removeItem(LANG_KEY);
    else localStorage.setItem(LANG_KEY, next);
  } catch {}
  applyStageLanguage(next === 'auto' ? computerLanguage() : next);
}
