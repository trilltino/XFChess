import { useState, type ReactNode } from "react";

export interface TabSpec<T extends string> {
  id: T;
  label: string;
  render: () => ReactNode;
}

interface TabbedPageProps<T extends string> {
  tabs: TabSpec<T>[];
  initial?: T;
  /** Shown at the right of the tab bar, for the active tab. */
  actions?: (active: T) => ReactNode;
}

/**
 * Tabs within one page. A tab stays mounted once opened, so switching away and back
 * keeps its state (a terminal's history, a half-filled form).
 */
export default function TabbedPage<T extends string>({ tabs, initial, actions }: TabbedPageProps<T>) {
  const first = initial ?? tabs[0].id;
  const [active, setActive] = useState<T>(first);
  const [opened, setOpened] = useState<Set<T>>(() => new Set([first]));

  const open = (id: T) => {
    setActive(id);
    setOpened((prev) => (prev.has(id) ? prev : new Set(prev).add(id)));
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "1rem", height: "100%" }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "1rem" }}>
        <div role="tablist" style={{ display: "flex", gap: "0.5rem" }}>
          {tabs.map((tab) => {
            const selected = tab.id === active;
            return (
              <button
                key={tab.id}
                role="tab"
                aria-selected={selected}
                onClick={() => open(tab.id)}
                style={{
                  padding: "0.5rem 1.1rem",
                  borderRadius: "100px",
                  fontSize: "13px",
                  fontWeight: 700,
                  cursor: "pointer",
                  border: selected ? "1px solid rgba(255,255,255,0.1)" : "1px solid var(--border)",
                  background: selected ? "var(--primary)" : "transparent",
                  color: selected ? "#fff" : "var(--text-dim)",
                }}
              >
                {tab.label}
              </button>
            );
          })}
        </div>
        {actions?.(active)}
      </div>
      {tabs.map((tab) =>
        opened.has(tab.id) ? (
          <div
            key={tab.id}
            role="tabpanel"
            hidden={tab.id !== active}
            style={{ flex: 1, minHeight: 0, display: tab.id === active ? undefined : "none" }}
          >
            {tab.render()}
          </div>
        ) : null,
      )}
    </div>
  );
}
