// What the user opened stays open until they fold it (用户：展开之后就是不能再折叠回去了): 查看全部 on the models',
// projects' and sessions' lists, each grouping by its own, folded again with 收起 at the list's end; and every session
// opened. They used to live in the lists' components and went
// with them, so switching tabs, opening a page and coming back, or a fresh reading folded them up again. Kept in the
// web view's storage, so a reopened panel or a restarted app has them as they were.

const KEY = 'starmeter.expanded';
export const PREVIEW_SIZE = 5;

/** Opened, a long list is drawn a batch at a time (用户：我担心有时候展开太多会卡顿): its first ones and twenty more,
 *  then twenty more each time its end comes near. Not kept: a reopened panel starts from the first batch again. */
export const REVEAL_BATCH = 20;
const revealed = $state<Record<string, number>>({});

export function listPreview<T>(name: string | null, items: T[], limit = PREVIEW_SIZE, active?: (item: T) => boolean) {
  if (!name || items.length <= limit) return { shown: items, button: null };
  const open = listOpen(name);
  const reach = revealed[name] ?? limit + REVEAL_BATCH;
  const count = open ? Math.min(items.length, reach) : limit;
  return {
    shown: items.slice(0, count),
    button: {
      open,
      total: items.length,
      working: !open && active ? items.slice(limit).filter(active).length : 0,
      pending: items.length - count,
      onreveal: () => { revealed[name] = reach + REVEAL_BATCH; },
      onclick: () => {
        if (open) {
          delete revealed[name];
          closeList(name);
        } else {
          openList(name);
        }
      },
    },
  };
}
/** Sessions are many over a month: only the last ones opened are kept. */
const SESSIONS_KEPT = 200;

type Saved = { lists: string[]; sessions: string[]; folded: string[] };

/** Whether the persisted storage already carries explicit v2 per-section `folded` state (false on legacy storage). */
let hasFolded = false;

function load(): Saved {
  try {
    const saved = JSON.parse((typeof localStorage !== 'undefined' && localStorage.getItem(KEY)) || '{}');
    const strings = (value: unknown) => (Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : []);
    hasFolded = Array.isArray(saved.folded);
    return { lists: strings(saved.lists), sessions: strings(saved.sessions), folded: strings(saved.folded) };
  } catch {
    hasFolded = false;
    return { lists: [], sessions: [], folded: [] };
  }
}

export const expanded = $state<Saved>(load());

function save() {
  try {
    localStorage.setItem(KEY, JSON.stringify({
      lists: expanded.lists,
      sessions: expanded.sessions.slice(-SESSIONS_KEPT),
      ...(hasFolded ? { folded: expanded.folded } : {}),
    }));
  } catch {
    // A web view without storage still keeps them for as long as it runs.
  }
}

/** A list shown whole: `model`, `project`, `sessions`, or `hub-fleet`. */
export const listOpen = (name: string) => expanded.lists.includes(name);

export function openList(name: string) {
  if (listOpen(name)) return;
  expanded.lists = [...expanded.lists, name];
  save();
}

export function closeList(name: string) {
  if (!listOpen(name)) return;
  expanded.lists = expanded.lists.filter((known) => known !== name);
  save();
}

/** Homepage sections folded independently (e.g. `home-plans`, `home-apis`, `home-services`), persisted across restarts. */
export const HOME_SECTIONS = ['home-plans', 'home-apis', 'home-services'] as const;
export const sectionFolded = (name: string) => expanded.folded.includes(name);

export function foldSection(name: string) {
  hasFolded = true;
  if (sectionFolded(name)) { save(); return; }
  expanded.folded = [...expanded.folded, name];
  save();
}

export function unfoldSection(name: string) {
  hasFolded = true;
  if (!sectionFolded(name)) { save(); return; }
  expanded.folded = expanded.folded.filter((known) => known !== name);
  save();
}

export function toggleSection(name: string) {
  if (sectionFolded(name)) unfoldSection(name); else foldSection(name);
}

/** Migrates legacy single-block `home-rows` fold state once on upgrade (FOLD-MIGRATE-1):
 *  - Legacy user with `allowCollapse = true` and `home-rows` NOT in `lists`: keep all three sections folded.
 *  - Legacy user with `allowCollapse = true` and `home-rows` in `lists`: keep all three sections open.
 *  - New users who already persisted `folded` keep their exact per-section choices untouched. */
export function migrateFolded(allowCollapse: boolean) {
  if (hasFolded || !allowCollapse) return;
  hasFolded = true;
  if (!expanded.lists.includes('home-rows')) {
    expanded.folded = [...HOME_SECTIONS];
  }
  save();
}

/** A homepage row (a plan, an API, a service) opened in place while 允许折叠 is on, as a tool card opens: kept with
 *  the lists as `row:<module>`, so it stays open across a reopened panel; they all start folded again when 允许折叠 is
 *  turned on, as the tool cards do. */
export const rowOpen = (key: string) => expanded.lists.includes(`row:${key}`);

export function toggleRow(key: string) {
  if (rowOpen(key)) closeList(`row:${key}`); else openList(`row:${key}`);
}

export function foldAllRows() {
  if (!expanded.lists.some((name) => name.startsWith('row:'))) return;
  expanded.lists = expanded.lists.filter((name) => !name.startsWith('row:'));
  save();
}

export const sessionOpen = (key: string) => expanded.sessions.includes(key);

export function toggleSession(key: string) {
  expanded.sessions = sessionOpen(key) ? expanded.sessions.filter((known) => known !== key) : [...expanded.sessions, key].slice(-SESSIONS_KEPT);
  save();
}
