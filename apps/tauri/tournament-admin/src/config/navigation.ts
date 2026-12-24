// The admin panel's pages and how the sidebar groups them: daily work at the top,
// occasional server tools at the bottom.

export type Page =
  | "dashboard"
  | "tournaments"
  | "create"
  | "detail"
  | "offline"
  | "live-games"
  | "explorer"
  | "puzzles"
  | "players"
  | "moderation"
  | "treasury"
  | "server"
  | "tx-debug"
  | "settings";

export interface NavItem {
  id: Page;
  label: string;
}

export interface NavGroup {
  title: string;
  items: NavItem[];
}

export const NAV_GROUPS: NavGroup[] = [
  { title: "OVERVIEW", items: [{ id: "dashboard", label: "Dashboard" }] },
  {
    title: "EVENTS",
    items: [
      { id: "tournaments", label: "Tournaments" },
      { id: "offline", label: "Offline Events" },
    ],
  },
  {
    title: "GAMES",
    items: [
      { id: "live-games", label: "Live Games" },
      { id: "explorer", label: "Game Explorer" },
      // No "puzzles" entry: parked until rewards are locked on chain. Today a funded
      // bounty pays from the server's own wallet, without checking who owns the solver's.
    ],
  },
  {
    title: "PLAYERS",
    items: [
      { id: "players", label: "Players" },
      { id: "moderation", label: "Disputes & Bans" },
    ],
  },
  { title: "MONEY", items: [{ id: "treasury", label: "Treasury" }] },
  {
    title: "SYSTEM",
    items: [
      { id: "server", label: "Server" },
      { id: "tx-debug", label: "Transaction Debugger" },
      { id: "settings", label: "Settings" },
    ],
  },
];

// Pages opened from another page rather than from the sidebar.
const OPENED_FROM: Partial<Record<Page, Page>> = { create: "tournaments", detail: "tournaments" };
const OWN_TITLES: Partial<Record<Page, string>> = { create: "New tournament", detail: "Tournament" };

/** The sidebar entry to highlight: a sub-page highlights the page it was opened from. */
export function navEntryFor(page: Page): Page {
  return OPENED_FROM[page] ?? page;
}

/** The header title, which always matches the page's sidebar name. */
export function pageTitle(page: Page): string {
  const own = OWN_TITLES[page];
  if (own) return own;
  for (const group of NAV_GROUPS) {
    const item = group.items.find((entry) => entry.id === page);
    if (item) return item.label;
  }
  return "Dashboard";
}

const COLLAPSED_GROUPS_KEY = "admin_nav_collapsed_groups";

/** The sidebar groups folded away, as left last time. */
export function loadCollapsedGroups(): string[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(COLLAPSED_GROUPS_KEY) ?? "[]");
    const titles = new Set(NAV_GROUPS.map((group) => group.title));
    return Array.isArray(saved) ? saved.filter((title): title is string => typeof title === "string" && titles.has(title)) : [];
  } catch {
    return [];
  }
}

/** Folds or unfolds one group, and remembers the result. */
export function toggleGroup(collapsed: string[], title: string): string[] {
  const next = collapsed.includes(title) ? collapsed.filter((t) => t !== title) : [...collapsed, title];
  try {
    localStorage.setItem(COLLAPSED_GROUPS_KEY, JSON.stringify(next));
  } catch {
    // Storage unavailable: the choice lasts until the panel closes.
  }
  return next;
}

const MENU_OPEN_KEY = "admin_menu_open";

/** Whether the menu was showing last time; shown unless it was hidden. */
export function loadMenuOpen(): boolean {
  try {
    return localStorage.getItem(MENU_OPEN_KEY) !== "false";
  } catch {
    return true;
  }
}

export function saveMenuOpen(open: boolean): void {
  try {
    localStorage.setItem(MENU_OPEN_KEY, String(open));
  } catch {
    // Storage unavailable: the choice lasts until the panel closes.
  }
}
