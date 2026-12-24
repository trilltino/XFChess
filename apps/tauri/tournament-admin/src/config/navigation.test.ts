import { beforeEach, describe, expect, it } from 'vitest';
import { NAV_GROUPS, loadCollapsedGroups, loadMenuOpen, navEntryFor, pageTitle, saveMenuOpen, toggleGroup, type Page } from './navigation';

const store = new Map<string, string>();
beforeEach(() => {
  store.clear();
  (globalThis as any).localStorage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => void store.set(k, v),
    removeItem: (k: string) => void store.delete(k),
  };
});

describe('collapsible groups', () => {
  it('folds and unfolds a group and remembers it', () => {
    const folded = toggleGroup([], 'GAMES');
    expect(folded).toEqual(['GAMES']);
    expect(loadCollapsedGroups()).toEqual(['GAMES']);
    expect(toggleGroup(folded, 'GAMES')).toEqual([]);
    expect(loadCollapsedGroups()).toEqual([]);
  });

  it('ignores saved names that are no longer groups, and bad data', () => {
    store.set('admin_nav_collapsed_groups', JSON.stringify(['GAMES', 'OLD', 3]));
    expect(loadCollapsedGroups()).toEqual(['GAMES']);
    store.set('admin_nav_collapsed_groups', '{not json');
    expect(loadCollapsedGroups()).toEqual([]);
  });
});

// Pages kept in the code but deliberately out of reach; navigation.ts says why.
const PARKED: Page[] = ['puzzles'];

describe('sidebar', () => {
  it('lists every page once, in six groups', () => {
    const ids = NAV_GROUPS.flatMap((group) => group.items.map((item) => item.id));
    expect(NAV_GROUPS.map((group) => group.title)).toEqual(['OVERVIEW', 'EVENTS', 'GAMES', 'PLAYERS', 'MONEY', 'SYSTEM']);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toHaveLength(11);
    expect(ids).toContain('offline');
    for (const page of PARKED) expect(ids).not.toContain(page);
  });

  it('reaches every page App can show, from the menu or from another page', async () => {
    // @ts-expect-error the panel's build has no Node types; vitest runs on Node.
    const { readFileSync } = await import('node:fs');
    const app: string = readFileSync(new URL('../App.tsx', import.meta.url), 'utf8');
    const shown = [...app.matchAll(/case "([a-z-]+)":/g)].map((match) => match[1] as Page);
    const inMenu = NAV_GROUPS.flatMap((group) => group.items.map((item) => item.id));
    expect(shown.length).toBeGreaterThan(10);
    for (const page of shown.filter((page) => !PARKED.includes(page))) expect(inMenu, page).toContain(navEntryFor(page));
    for (const page of inMenu) expect(shown, page).toContain(page);
  });

  it('keeps creating and opening a tournament under Tournaments', () => {
    expect(navEntryFor('create')).toBe('tournaments');
    expect(navEntryFor('detail')).toBe('tournaments');
    expect(navEntryFor('treasury')).toBe('treasury');
  });
});

describe('pageTitle', () => {
  it('uses the sidebar name, so a page has one name', () => {
    for (const group of NAV_GROUPS) {
      for (const item of group.items) expect(pageTitle(item.id)).toBe(item.label);
    }
  });

  it('names the pages opened from Tournaments', () => {
    expect(pageTitle('create')).toBe('New tournament');
    expect(pageTitle('detail')).toBe('Tournament');
    expect(pageTitle('nowhere' as Page)).toBe('Dashboard');
  });
});

describe('menu visibility', () => {
  it('shows the menu until it is hidden, and remembers that', () => {
    expect(loadMenuOpen()).toBe(true);
    saveMenuOpen(false);
    expect(loadMenuOpen()).toBe(false);
    saveMenuOpen(true);
    expect(loadMenuOpen()).toBe(true);
  });
});
