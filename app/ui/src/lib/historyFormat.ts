// Shared formatting and pagination merge helpers for per-request History views (PanelHistory & StageHistory).
import { currency } from './format';
import { t } from './i18n.svelte';
import type { HistoryItem } from './types';

/** Append older cursor-paged rows while strictly deduplicating by id (never trigger Svelte duplicate-key errors). */
export function mergeHistoryTail(existing: HistoryItem[], older: HistoryItem[]): HistoryItem[] {
  if (!older.length) return existing;
  const seen = new Set(existing.map((row) => row.id));
  const extra: HistoryItem[] = [];
  for (const row of older) {
    if (seen.has(row.id)) continue;
    seen.add(row.id);
    extra.push(row);
  }
  return extra.length ? [...existing, ...extra] : existing;
}

/** Prepend newly arrived head rows (newest first) while preserving already-loaded older pages and unique ids. */
export function mergeHistoryHead(existing: HistoryItem[], fresh: HistoryItem[]): HistoryItem[] {
  const seen = new Set<string>();
  const merged: HistoryItem[] = [];
  for (const row of fresh) {
    if (seen.has(row.id)) continue;
    seen.add(row.id);
    merged.push(row);
  }
  for (const row of existing) {
    if (seen.has(row.id)) continue;
    seen.add(row.id);
    merged.push(row);
  }
  return merged;
}

/** Local timestamp: HH:MM:SS for today, MM/DD HH:MM:SS for this year, YYYY/MM/DD HH:MM for earlier years. */
export function historyTime(ts: number): string {
  const date = new Date(ts * 1000);
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, '0');
  const hms = `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
  const sameDay = date.getFullYear() === now.getFullYear() && date.getMonth() === now.getMonth() && date.getDate() === now.getDate();
  if (sameDay) return hms;
  const md = `${pad(date.getMonth() + 1)}/${pad(date.getDate())}`;
  if (date.getFullYear() === now.getFullYear()) return `${md} ${hms}`;
  return `${date.getFullYear()}/${md} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** Compact token count: exact integer under 1K (4, 271, 544), 1 decimal under 10K (2.2K), rounded K/M above (410K). */
export function historyTokens(value: number): string {
  const n = Math.max(0, Math.round(value));
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 10_000_000 ? 0 : 1)}M`;
  if (n >= 10_000) return `${Math.round(n / 1000)}K`;
  if (n >= 1000) return `${(n / 1000).toFixed(1)}K`;
  return String(n);
}

/** Duration in milliseconds formatted cleanly like Magpie: 1.4 秒, 8.7 秒, 10 秒, 35 秒. */
export function historySec(ms: number | null | undefined): string {
  if (ms == null || !(ms > 0)) return '—';
  const sec = ms / 1000;
  const text = sec >= 10 ? String(Math.round(sec)) : sec.toFixed(1);
  return t('{n} 秒', { n: text });
}

/** Decode speed in tokens/sec: 66 token/秒, 1 token/秒, or —. */
export function historySpeed(speed: number | null | undefined): string {
  if (speed == null || !(speed > 0)) return '—';
  return t('{n} token/秒', { n: String(Math.max(1, Math.round(speed))) });
}

/** Cost formatted in the user's selected currency (3 decimals under 1.00 like $0.046, 2 decimals above). */
export function historyCost(usd: number | null | undefined): string {
  if (usd == null || !Number.isFinite(usd)) return '—';
  const shown = currency.convert(usd);
  const digits = shown > 0 && shown < 1 ? 3 : 2;
  return `${currency.symbol}${shown.toFixed(digits)}`;
}

/** Cache hit percentage: 99.35% or —. */
export function historyCacheRate(rate: number | null | undefined): string {
  if (rate == null || !Number.isFinite(rate)) return '—';
  return `${rate.toFixed(2)}%`;
}

/** Status tone for HTTP status badge coloring. */
export function historyStatusKind(status: number | null | undefined): 'ok' | 'warn' | 'err' | 'none' {
  if (status == null) return 'none';
  if (status >= 200 && status < 300) return 'ok';
  if (status >= 400 && status < 500) return 'warn';
  if (status >= 500) return 'err';
  return 'ok';
}
