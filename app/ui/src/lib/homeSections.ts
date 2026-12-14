// The homepage's rows fall into three groups under the cards: 订阅, API and 服务 (HomePage.svelte). The dashboard's
// shortcut line points into them, so both read a row's group the same way.
import { usageShare } from './detail';
import type { Entry } from './types';

export type SectionId = 'home-plans' | 'home-apis' | 'home-services';

const PLAN_MODULES = new Set(['chatgpt', 'minimax']);
const API_MODULES = new Set(['deepseek', 'grok']);

export function sectionOf(entry: Entry): SectionId {
  if (entry.module) {
    if (PLAN_MODULES.has(entry.module) || entry.module.endsWith('-subscription')) return 'home-plans';
    if (API_MODULES.has(entry.module) || entry.module.endsWith('-api')) return 'home-apis';
    return 'home-services';
  }
  if (usageShare(entry) !== null || (entry.gauges?.length ?? 0) > 0) return 'home-plans';
  if (/\bAPI\b/i.test(entry.label)) return 'home-apis';
  return 'home-services';
}

/** A plan's name without 订阅 or "plan" after it: Claude, ChatGPT. */
export const shortPlan = (label: string) => label.replace(/(?:\s*(?:订阅|訂閱|plan|Plan))$/i, '').trim() || label;
