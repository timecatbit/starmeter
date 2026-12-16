import { tick } from 'svelte';
import { backend } from './backend';
import { PREVIEW_SIZE } from './expanded.svelte';
import { mergeHistoryTail, refreshedHistory } from './historyFormat';
import type { HistoryPage, HistoryQuery } from './types';

const BATCH = 20;
const EMPTY: HistoryPage = { items: [], total: 0, hotCount: 0, archivedCount: 0, hasMore: false, sources: [] };

export class HistoryList {
  page = $state.raw<HistoryPage>(EMPTY);
  expanded = $state(false);
  loading = $state(true);
  loadingMore = $state(false);
  failed = $state(false);
  private filters: HistoryQuery = {};
  private preview = PREVIEW_SIZE;
  private turn = 0;
  private lastHead = 0;
  private polling = false;
  private rows?: HTMLElement;
  private pendingHead = $state.raw<HistoryPage | null>(null);

  // One mount for the panel list, the phone cards or the desktop table. Rotation replaces it.
  trackRows = (node: HTMLElement) => {
    this.rows = node;
    return { destroy: () => { if (this.rows === node) this.rows = undefined; } };
  };

  get hasNew() { return this.pendingHead !== null; }

  private readingOlder() {
    const rows = this.rows;
    if (!rows?.isConnected) return false;
    const viewport = rows.closest('.viewport, .stage.side:not(.flow):not(.hub-stack) .rest, .stage:not(.flow) .scroll');
    const top = Math.max(0, viewport?.getBoundingClientRect().top ?? 0);
    return rows.getBoundingClientRect().top < top - 1 || !!rows.querySelector('[aria-expanded="true"]');
  }

  private takeHead() {
    if (!this.pendingHead) return;
    ++this.turn;
    this.polling = this.loadingMore = this.failed = false;
    const head = this.pendingHead;
    this.pendingHead = null;
    this.page = { ...head, ...refreshedHistory(this.expanded ? this.page.items : [], head) };
  }

  async showNew() {
    this.takeHead();
    await tick();
    const list = this.rows?.closest<HTMLElement>('.panel-history, .stage-history');
    if (list) {
      list.scrollIntoView({ block: 'start' });
      // The web page's bar stays at the top as the page scrolls. Bring the list's head out from under it.
      const bar = list.closest('.stage')?.querySelector('.bar')?.getBoundingClientRect();
      const top = list.getBoundingClientRect();
      const under = bar && bar.left < top.right && bar.right > top.left ? bar.bottom - top.top : 0;
      if (under > 0) {
        list.style.scrollMarginTop = `${under + 8}px`;
        list.scrollIntoView({ block: 'start' });
        list.style.scrollMarginTop = '';
      }
    }
    this.rows?.querySelector<HTMLButtonElement>('button')?.focus({ preventScroll: true });
  }

  get showTotal() {
    return !this.loading && (!this.failed || this.expanded);
  }

  // The archive badge counts the whole archive, never just the results of a filter.
  get showArchiveTotal() {
    return this.showTotal && this.page.archivedCount > 0 && !this.filters.source && this.filters.scope === 'all' && !this.filters.q;
  }

  reset(source: string, scope: HistoryQuery['scope'], query = '') {
    this.pendingHead = null;
    this.filters = { source: source === 'all' ? undefined : source, scope, q: query || undefined };
    this.preview = source === 'all' && scope === 'all' && !query ? PREVIEW_SIZE : BATCH;
    // Keep the controls in place while a new filter loads, never the previous filter's rows.
    this.page = { ...EMPTY, sources: this.page.sources, archivedCount: this.page.archivedCount };
    this.expanded = false;
    this.loading = true;
    this.loadingMore = false;
    this.failed = false;
    void this.read('first');
  }

  retry() {
    if (this.expanded) {
      this.more();
    } else {
      this.reset(this.filters.source ?? 'all', this.filters.scope, this.filters.q);
    }
  }

  toggle() {
    if (this.loading) return;
    // 查看全部 continues down from the current cursor, even when a new preview is waiting.
    // Only 收起 returns to the latest preview.
    if (this.expanded) this.takeHead();
    this.expanded = !this.expanded;
    if (this.expanded) {
      this.more();
      return;
    }
    ++this.turn;
    this.polling = false;
    this.loadingMore = false;
    this.failed = false;
    const { items, hasMore } = this.page;
    this.page = { ...this.page, items: items.slice(0, this.preview), hasMore: hasMore || items.length > this.preview };
  }

  more() {
    if (!this.expanded || this.loading || this.loadingMore || !this.page.hasMore) return;
    this.loadingMore = true;
    this.failed = false;
    void this.read('tail');
  }

  refreshHead() {
    if (this.loading || this.loadingMore || this.polling || this.filters.scope === 'archived' || document.hidden) return;
    if (Date.now() - this.lastHead < 2_500) return;
    void this.read('head');
  }

  private async read(part: 'first' | 'head' | 'tail') {
    const turn = ++this.turn;
    const previous = this.page;
    const tail = part === 'tail' ? previous.items.at(-1) : undefined;
    this.polling = part === 'head';
    this.lastHead = Date.now();
    try {
      const page = await backend.history({
        ...this.filters, limit: this.expanded ? BATCH : this.preview, beforeTs: tail?.ts, beforeId: tail?.id,
      });
      if (turn !== this.turn) return;
      if (part === 'head') {
        // A burst larger than one page can replace every row, including the one being read.
        // Hold only new arrivals. A removal (e.g. a gateway correction) still reconciles now.
        const first = previous.items[0], newest = page.items[0];
        if (first && newest && newest.ts >= first.ts && newest.id !== first.id &&
            !previous.items.some(row => row.id === newest.id) && this.readingOlder()) {
          this.pendingHead = page;
          return;
        }
        this.pendingHead = null;
      }
      if (part !== 'head' || !this.expanded || !page.hasMore) this.failed = false;
      if (part === 'tail') {
        const items = mergeHistoryTail(previous.items, page.items);
        this.failed = page.hasMore && items.length === previous.items.length;
        this.page = { ...page, items };
      } else {
        const keep = part === 'head' && this.expanded ? previous.items : [];
        this.page = { ...page, ...refreshedHistory(keep, page) };
      }
    } catch {
      if (turn !== this.turn) return;
      if (part === 'first') this.page = { ...previous, items: [], total: 0, hasMore: false };
      if (part !== 'head') this.failed = true;
    } finally {
      if (turn === this.turn) {
        this.loading = false;
        this.loadingMore = false;
        this.polling = false;
      }
    }
  }
}
