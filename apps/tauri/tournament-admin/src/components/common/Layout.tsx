import { useState, useEffect } from "react";
import { useAuth } from "../../hooks/useAuth";
import { apiClient } from "../../services/api";
import { startPolling } from "../../services/poll";
import { LIGHT_HEX, serverLight, type ServerLight } from "../../services/serverStatus";
import { networkBadge } from "../../config/environments";
import { NAV_GROUPS, initials, loadCollapsedGroups, navEntryFor, pageTitle, toggleGroup, type Page } from "../../config/navigation";

interface LayoutProps {
  children: React.ReactNode;
  currentPage?: Page;
  onPageChange?: (page: Page) => void;
}

export default function Layout({ children, currentPage = "dashboard", onPageChange }: LayoutProps) {
  const { logout, authState } = useAuth();
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const isProd = authState.env === "production";

  // One light: green only when the server answers, is healthy and its jobs are ticking.
  const [light, setLight] = useState<ServerLight>({ color: "yellow", label: "Checking", detail: "Checking the server…" });
  useEffect(() => startPolling(async (active) => {
    const [health, workers] = await Promise.all([apiClient.getHealth(), apiClient.getTasksStatus()]);
    if (!active()) return;
    setLight(serverLight({
      reachable: health.ok || health.error?.status !== undefined,
      healthy: health.ok && health.data?.status === "ok",
      workers: workers.ok && workers.data && typeof workers.data === "object" ? workers.data : null,
    }));
  }, 10000), [authState.backend_url]);

  // Which Solana network the signed-in server runs on, for the banner.
  const [cluster, setCluster] = useState<string | undefined>(undefined);
  useEffect(() => {
    let cancelled = false;
    void apiClient.getRuntimeInfo().then((info) => {
      if (!cancelled && info.ok && info.data) setCluster(info.data.cluster);
    });
    return () => {
      cancelled = true;
    };
  }, [authState.backend_url]);
  const network = networkBadge(cluster);

  const highlighted = navEntryFor(currentPage);
  const [collapsedGroups, setCollapsedGroups] = useState<string[]>(loadCollapsedGroups);

  return (
    <div style={{
      display: "flex",
      height: "100%",
      width: "100%",
      backgroundColor: "var(--bg)",
      fontFamily: "'Outfit', sans-serif",
      overflowX: "hidden",
      position: "relative",
    }}>
      <div className="onboarding-bg" />
      
      {/* Sidebar */}
      <div style={{
        width: sidebarOpen ? "250px" : "80px",
        flexShrink: 0,
        backgroundColor: "rgba(10, 33, 26, 0.85)",
        backdropFilter: "blur(20px)",
        borderRight: "1px solid var(--border)",
        transition: "width 0.4s cubic-bezier(0.16, 1, 0.3, 1)",
        overflow: "hidden",
        zIndex: 10,
        height: "100%",
        display: "flex",
        flexDirection: "column",
      }}>

        <nav style={{
          padding: "0.75rem 0",
          overflowY: "auto",
          scrollbarWidth: "none",
          flex: 1,
        }}>
          {NAV_GROUPS.map((group, index) => {
            // A folded group stays folded only while the sidebar shows names.
            const folded = sidebarOpen && collapsedGroups.includes(group.title);
            const holdsCurrent = group.items.some((item) => item.id === highlighted);
            return (
            <div key={group.title} style={{ marginTop: index === 0 ? 0 : "0.75rem" }}>
              {sidebarOpen ? (
                <button
                  onClick={() => setCollapsedGroups((prev) => toggleGroup(prev, group.title))}
                  aria-expanded={!folded}
                  title={folded ? `Show ${group.title.toLowerCase()}` : `Hide ${group.title.toLowerCase()}`}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    width: "calc(100% - 1.5rem)",
                    margin: "0.25rem 0.75rem",
                    padding: "0.25rem 1rem",
                    background: "none",
                    border: "none",
                    borderRadius: "8px",
                    cursor: "pointer",
                    fontSize: "10px",
                    fontWeight: 800,
                    letterSpacing: "1.5px",
                    color: folded && holdsCurrent ? "var(--primary)" : "rgba(255,255,255,0.3)",
                  }}
                >
                  <span>{group.title}</span>
                  <span style={{ fontSize: "9px" }}>{folded ? "▸" : "▾"}</span>
                </button>
              ) : index > 0 ? (
                <div style={{ height: "1px", margin: "0 1.25rem 0.5rem", backgroundColor: "var(--border)" }} />
              ) : null}
              {!folded && group.items.map((item) => {
                const selected = highlighted === item.id;
                return (
                  <div
                    key={item.id}
                    title={item.label}
                    onClick={() => onPageChange?.(item.id)}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: sidebarOpen ? "flex-start" : "center",
                      padding: sidebarOpen ? "0.6rem 1rem" : "0.6rem 0",
                      margin: "0.1rem 0.75rem",
                      borderRadius: "6px",
                      cursor: "pointer",
                      backgroundColor: selected ? "var(--primary)" : "transparent",
                      color: selected ? "#ffffff" : "var(--text-dim)",
                      transition: "all 0.2s ease",
                      border: selected ? "1px solid rgba(255,255,255,0.1)" : "1px solid transparent",
                    }}
                    onMouseEnter={(e) => {
                      if (!selected) {
                        e.currentTarget.style.backgroundColor = "var(--glass)";
                        e.currentTarget.style.borderColor = "var(--border)";
                      }
                    }}
                    onMouseLeave={(e) => {
                      if (!selected) {
                        e.currentTarget.style.backgroundColor = "transparent";
                        e.currentTarget.style.borderColor = "transparent";
                      }
                    }}
                  >
                    <span style={{ fontSize: sidebarOpen ? "14px" : "12px", fontWeight: sidebarOpen ? 400 : 800 }}>
                      {sidebarOpen ? item.label : initials(item.label)}
                    </span>
                  </div>
                );
              })}
            </div>
            );
          })}
        </nav>
        <button
          onClick={() => setSidebarOpen(!sidebarOpen)}
          title={sidebarOpen ? "Narrow the menu" : "Widen the menu"}
          style={{
            background: "none",
            border: "none",
            borderTop: "1px solid var(--border)",
            borderRadius: 0,
            color: "var(--text-dim)",
            cursor: "pointer",
            fontSize: "14px",
            padding: "0.6rem",
            textAlign: sidebarOpen ? "right" : "center",
          }}
        >
          {sidebarOpen ? "◀" : "▶"}
        </button>
      </div>

      {/* Main Content */}
      <div style={{
        flex: 1,
        minWidth: 0,
        height: "100%",
        display: "flex",
        flexDirection: "column",
      }}>
        {/* No banner on the live devnet server. One appears only when it matters:
            real money (or an unknown network), or a server on this PC. */}
        {(network?.realMoney || !isProd) && (
          <div style={{
            padding: "4px 1.25rem",
            fontSize: "11px",
            fontWeight: 800,
            letterSpacing: "1.5px",
            textAlign: "center",
            color: network?.realMoney ? "#1a1a1a" : "#fff",
            backgroundColor: network?.realMoney ? "#facc15" : "#14532d",
          }}>
            {isProd ? "LIVE SERVER" : `LOCAL SERVER ON THIS PC — ${authState.backend_url}`}
            {network && ` · ${network.text}`}
          </div>
        )}
        {/* Header */}
        <header style={{
          backgroundColor: "var(--surface)",
          backdropFilter: "blur(20px)",
          borderBottom: "1px solid var(--border)",
          padding: "0.55rem 1.25rem",
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
        }}>
          <div>
            <h1 style={{
              color: "var(--text)",
              margin: 0,
              fontSize: "18px",
              fontWeight: 700,
              letterSpacing: "-0.02em",
            }}>
              {pageTitle(currentPage)}
            </h1>
          </div>

          <div style={{
            display: "flex",
            alignItems: "center",
            gap: "0.75rem",
          }}>
            <div
              title={network ? `${light.detail} ${network.text}.` : light.detail}
              role="status"
              aria-label={light.label}
              style={{ display: "flex", alignItems: "center", padding: "4px" }}
            >
              <div style={{
                width: "10px",
                height: "10px",
                borderRadius: "50%",
                backgroundColor: LIGHT_HEX[light.color],
                boxShadow: `0 0 8px ${LIGHT_HEX[light.color]}`,
              }} />
            </div>

            <button
              onClick={logout}
              style={{
                backgroundColor: "rgba(239, 68, 68, 0.12)",
                color: "#ef4444",
                border: "1px solid rgba(239, 68, 68, 0.3)",
                borderRadius: "100px",
                padding: "0.5rem 1.1rem",
                fontSize: "13px",
                fontWeight: 600,
                backdropFilter: "none",
                transition: "background-color 0.2s ease",
              }}
              onMouseEnter={(e) => {
                e.currentTarget.style.backgroundColor = "rgba(239, 68, 68, 0.22)";
              }}
              onMouseLeave={(e) => {
                e.currentTarget.style.backgroundColor = "rgba(239, 68, 68, 0.12)";
              }}
            >
              Logout
            </button>
          </div>
        </header>

        {/* Page Content */}
        <main style={{
          flex: 1,
          minHeight: 0,
          padding: "0.75rem 1.25rem",
          overflow: "auto",
        }}>
          {children}
        </main>
      </div>
    </div>
  );
}
