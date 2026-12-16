import { useState, useEffect } from "react";
import { apiClient } from "../services/api";
import { useAuth } from "../hooks/useAuth";
import { getOpsConfig } from "../config/environments";
import { deploymentCommands, resourcePercentages } from "../services/operations";
import { startPolling } from "../services/poll";

interface WalletData { pubkey: string; balance_lamports: number; balance_sol: string; }
interface NodeCheck { label: string; url: string; status: "checking" | "online" | "offline"; }
const FEEPAYER_THRESHOLD_KEY = "feepayer_threshold_sol";
function getFeepayerThreshold() { return parseFloat(localStorage.getItem(FEEPAYER_THRESHOLD_KEY) || "0.5"); }

/** Health, live counts and alerts; an alert links to the page that deals with it. */
export default function Dashboard({ onOpenDisputes }: { onOpenDisputes?: () => void }) {
  type MainTab = "CONSOLE" | "AUDIT" | "INFRA" | "TELEMETRY";
  const [activeTab, setActiveTab] = useState<MainTab>("CONSOLE");
  const { authState } = useAuth();
  const backendUrl = authState.backend_url;
  const [onlineCount, setOnlineCount] = useState(0);
  const [gamesInProgress, setGamesInProgress] = useState(0);
  const [txConfirmed, setTxConfirmed] = useState(0);
  const [erStaleCount, setErStaleCount] = useState(0);
  const [erConnected, setErConnected] = useState(false);
  // Worker metric groups from /admin/metrics/summary. These counters were
  // always being collected — they just had no route into this panel.
  type MetricGroup = Record<string, number | null>;
  const [workers, setWorkers] = useState<Record<string, MetricGroup>>({});
  const [cpuUsage, setCpuUsage] = useState<number | null>(null);
  const [ramUsage, setRamUsage] = useState<number | null>(null);
  const [rates, setRates] = useState<Record<string, number>>({});
  type WalletKey = "feepayer" | "vps_signer" | "kyc_signer" | "treasury";
  const WALLET_LABELS: Record<WalletKey, string> = {
    feepayer: "FEEPAYER",
    vps_signer: "VPS AUTHORITY",
    kyc_signer: "KYC AUTHORITY",
    treasury: "TREASURY AUTHORITY",
  };
  const [wallets, setWallets] = useState<Record<WalletKey, WalletData> | undefined>();
  const [flaggedGames, setFlaggedGames] = useState(0);

  const [logs, setLogs] = useState<string[]>([]);

  const [taskStatus, setTaskStatus] = useState<Record<string, { last_tick: number | null; status: string; age_seconds?: number }>>({});
  const [dbStats, setDbStats] = useState<{ sessions_rows: number; games_rows: number; users_rows: number; db_mb: number } | null>(null);
  const [tlsExpiry, setTlsExpiry] = useState<{ domain: string; days_remaining: number | null; status: string }[]>([]);
  const [nodeChecks, setNodeChecks] = useState<NodeCheck[]>([
    { label: "Backend API", url: `${backendUrl}/health`, status: "checking" },
  ]);

  const [auditEntries, setAuditEntries] = useState<{ timestamp: number; actor: string; action: string; target: string; result: string }[]>([]);

  const feepayerThreshold = getFeepayerThreshold();
  const addLog = (msg: string) => setLogs(prev => [...prev.slice(-199), `[${new Date().toLocaleTimeString()}] ${msg}`]);

  useEffect(() => startPolling(async active => {
    const [ms, wb, rr, ar] = await Promise.all([
      apiClient.getMetricsSummary(), apiClient.getWalletBalances(),
      apiClient.getExchangeRates(), apiClient.getAntiCheatReports(),
    ]);
    if (!active()) return;
    if (ms.ok && ms.data) {
      setOnlineCount(ms.data.online_count);
      setGamesInProgress(ms.data.games_in_progress);
      setTxConfirmed(ms.data.transactions_confirmed_solana);
      setErStaleCount(ms.data.er_stale_delegated_count);
      setErConnected(ms.data.er_subscription_connected);
      setWorkers({ settlement: ms.data.settlement ?? {}, schedulers: ms.data.schedulers ?? {},
        anticheat: ms.data.anticheat ?? {}, prizes: ms.data.prizes ?? {}, guards: ms.data.guards ?? {} });
      const resources = resourcePercentages(ms.data.resources);
      setCpuUsage(resources.cpu); setRamUsage(resources.ram);
    } else { setCpuUsage(null); setRamUsage(null); }
    if (wb.ok) setWallets(wb.data);
    if (rr.ok && rr.data) setRates(rr.data.rates);
    if (ar.ok && ar.data) setFlaggedGames(ar.data.reports.length);
  }, 5000), [backendUrl]);

  useEffect(() => startPolling(async active => {
    const [ts, ds, tl, health] = await Promise.all([
      apiClient.getTasksStatus(), apiClient.getDbStats(), apiClient.getTlsExpiry(), apiClient.getHealth(),
    ]);
    if (!active()) return;
    if (ts.ok) setTaskStatus(ts.data);
    if (ds.ok) setDbStats(ds.data);
    if (tl.ok) setTlsExpiry(Array.isArray(tl.data) ? tl.data : [tl.data]);
    setNodeChecks([{ label: "Backend API", url: `${backendUrl}/health`,
      status: health.ok && health.data?.status === "ok" ? "online" : "offline" }]);
  }, 30000), [backendUrl]);

  useEffect(() => {
    if (activeTab !== "AUDIT") return;
    return startPolling(async active => {
      const r = await apiClient.getAuditLog(100);
      if (active() && r.ok) setAuditEntries(r.data.entries ?? []);
    }, 10000);
  }, [activeTab, backendUrl]);

  useEffect(() => {
    if (activeTab !== "CONSOLE") return;
    return startPolling(async active => {
      const r = await apiClient.getLogsStream();
      if (active() && r.ok && r.data?.lines) {
        setLogs(prev => [...prev, ...(r.data.lines as string[]).filter(l => !prev.includes(l))].slice(-200));
      }
    }, 5000);
  }, [activeTab, backendUrl]);

  const showDeploymentCommand = () => {
    const commands = deploymentCommands(getOpsConfig());
    addLog(commands.problem ?? `Run from the repository terminal: ${commands.deploy}`);
  };

  const fpBalance = parseFloat(wallets?.feepayer?.balance_sol?.replace(" SOL", "") ?? "999");
  const fpLow = fpBalance < feepayerThreshold;
  const sym = (code: string) => ({ usd: "$", gbp: "£", eur: "€", cad: "CA$", brl: "R$" }[code.toLowerCase()] ?? "");

  const tabBtn = (t: MainTab) => ({
    background: "none", border: "none", fontSize: "11px", fontWeight: "bold" as const, letterSpacing: "1px",
    cursor: "pointer", padding: "4px 8px", borderRadius: "4px",
    color: activeTab === t ? "var(--primary)" : "var(--text-dim)",
    backgroundColor: activeTab === t ? "rgba(173,92,47,0.1)" : "transparent",
  });

  return (
    <div style={{ padding: "1.5rem", height: "100%", display: "flex", flexDirection: "column", gap: "1.5rem" }}>
      {fpLow && (
        <div style={{ padding: "0.75rem 1.25rem", backgroundColor: "rgba(239,68,68,0.15)", border: "1px solid rgba(239,68,68,0.4)", borderRadius: "12px", color: "#f87171", fontSize: "12px", fontWeight: "700" }}>
          FEEPAYER LOW — {wallets?.feepayer?.balance_sol} (threshold: {feepayerThreshold} SOL). TOP UP REQUIRED.
        </div>
      )}

      {flaggedGames > 0 && (
        <button onClick={onOpenDisputes} style={{ padding: "0.75rem 1.25rem", backgroundColor: "rgba(251,191,36,0.12)", border: "1px solid rgba(251,191,36,0.4)", borderRadius: "12px", color: "#fbbf24", fontSize: "12px", fontWeight: "700", textAlign: "left", cursor: "pointer" }}>
          {flaggedGames} {flaggedGames === 1 ? "GAME" : "GAMES"} FLAGGED FOR REVIEW — OPEN DISPUTES &amp; BANS
        </button>
      )}

      <div style={{ display: "grid", gridTemplateColumns: "repeat(5, 1fr)", gap: "1.25rem" }}>
        <MetricCard label="PLAYERS IN GAME"   value={onlineCount}      icon="" color="var(--primary)" />
        <MetricCard label="GAMES IN PROGRESS" value={gamesInProgress}  icon="" color="#3b82f6" />
        <MetricCard label="CONFIRMED TXS"     value={txConfirmed}      icon="" color="var(--accent)" />
        <MetricCard label="TREASURY"          value={wallets?.treasury?.balance_sol || "0.00 SOL"} icon="" color="#4ade80" />
        <MetricCard
          label="ER HEALTH"
          value={erStaleCount > 0 ? `${erStaleCount} STUCK` : erConnected ? "LIVE" : "POLL-ONLY"}
          icon=""
          color={erStaleCount > 0 ? "#ef4444" : erConnected ? "#4ade80" : "#fbbf24"}
        />
      </div>

      <div style={{ display: "grid", gridTemplateColumns: "3fr 1fr", gap: "1.5rem", flex: 1, minHeight: 0 }}>
        <div style={{ display: "flex", flexDirection: "column", backgroundColor: "rgba(10,33,26,0.4)", backdropFilter: "blur(20px)", border: "1px solid var(--border)", borderRadius: "24px", overflow: "hidden" }}>
          {/* Tab bar */}
          <div style={{ padding: "0.75rem 1.25rem", backgroundColor: "rgba(255,255,255,0.05)", borderBottom: "1px solid var(--border)", display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <div style={{ display: "flex", gap: "0.5rem" }}>
              {(["CONSOLE", "AUDIT", "INFRA", "TELEMETRY"] as MainTab[]).map(t => (
                <button key={t} onClick={() => setActiveTab(t)} style={tabBtn(t)}>
                  {t}
                </button>
              ))}
            </div>
          </div>

          {/* CONSOLE */}
          {activeTab === "CONSOLE" && (
            <div style={{ flex: 1, display: "flex", flexDirection: "column", overflow: "hidden" }}>
              <div style={{ flex: 1, padding: "1.25rem", overflowY: "auto", fontFamily: "monospace", fontSize: "12px", lineHeight: "1.6" }}>
                {logs.length === 0 && <div style={{ color: "rgba(255,255,255,0.1)" }}>Waiting for log output…</div>}
                {logs.map((l, i) => {
                  const col = l.includes("ERROR") ? "#f87171" : l.includes("WARN") ? "#fbbf24" : "var(--primary)";
                  return <div key={i} style={{ marginBottom: "2px", color: col }}><span style={{ color: "var(--accent)", marginRight: "8px", opacity: 0.7 }}>&gt;</span>{l}</div>;
                })}
              </div>

            </div>
          )}

          {/* TELEMETRY */}
          {activeTab === "TELEMETRY" && (
            <div style={{ flex: 1, padding: "1.5rem", overflowY: "auto", display: "flex", flexDirection: "column", gap: "1.25rem" }}>
              <div style={{ fontSize: "10px", color: "var(--text-dim)", fontStyle: "italic" }}>
                Live counters from the background workers. Values are process-lifetime totals and reset when the backend restarts &mdash; Prometheus holds the history.
              </div>
              <MetricGroupPanel title="SETTLEMENT WORKER" group={workers.settlement} />
              <MetricGroupPanel title="SCHEDULERS" group={workers.schedulers} />
              <MetricGroupPanel title="ANTI-CHEAT" group={workers.anticheat} />
              <MetricGroupPanel title="PRIZE DISTRIBUTION" group={workers.prizes} />
              <MetricGroupPanel title="GUARDS &amp; RATE LIMITS" group={workers.guards} />
            </div>
          )}

          {/* AUDIT */}
          {activeTab === "AUDIT" && (
            <div style={{ flex: 1, overflowY: "auto" }}>
              <table style={{ width: "100%", borderCollapse: "collapse", fontSize: "11px" }}>
                <thead style={{ position: "sticky", top: 0, backgroundColor: "rgba(10,33,26,0.95)" }}>
                  <tr>{["TIME", "ACTOR", "ACTION", "TARGET", "RESULT"].map(h => (
                    <th key={h} style={{ padding: "10px 12px", textAlign: "left", color: "var(--text-dim)", fontWeight: "800", fontSize: "10px", letterSpacing: "1px", borderBottom: "1px solid var(--border)" }}>{h}</th>
                  ))}</tr>
                </thead>
                <tbody>
                  {auditEntries.length === 0 && <tr><td colSpan={5} style={{ padding: "3rem", textAlign: "center", color: "var(--text-dim)", fontStyle: "italic" }}>No audit entries yet.</td></tr>}
                  {auditEntries.map((e, i) => (
                    <tr key={i} style={{ borderBottom: "1px solid rgba(255,255,255,0.03)" }}>
                      <td style={{ padding: "8px 12px", fontFamily: "monospace", color: "var(--text-dim)", whiteSpace: "nowrap" }}>{new Date(e.timestamp * 1000).toLocaleTimeString()}</td>
                      <td style={{ padding: "8px 12px", color: "#fff" }}>{e.actor}</td>
                      <td style={{ padding: "8px 12px", color: "var(--primary)", fontFamily: "monospace" }}>{e.action}</td>
                      <td style={{ padding: "8px 12px", fontFamily: "monospace", color: "var(--text-dim)" }}>{e.target}</td>
                      <td style={{ padding: "8px 12px", color: e.result === "ok" ? "#4ade80" : "var(--text-dim)" }}>{e.result}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

          {/* INFRA */}
          {activeTab === "INFRA" && (
            <div style={{ flex: 1, padding: "1.5rem", overflowY: "auto", display: "flex", flexDirection: "column", gap: "1.5rem" }}>
              {dbStats && (
                <InfraSection title="DATABASE">
                  <div style={{ display: "grid", gridTemplateColumns: "repeat(2, 1fr)", gap: "12px" }}>
                    <Stat label="Sessions" value={dbStats.sessions_rows.toLocaleString()} />
                    <Stat label="Games" value={dbStats.games_rows.toLocaleString()} />
                    <Stat label="Users" value={dbStats.users_rows.toLocaleString()} />
                    <Stat label="DB Size" value={`${dbStats.db_mb.toFixed(2)} MB`} />
                  </div>
                </InfraSection>
              )}
              {tlsExpiry.length > 0 && (
                <InfraSection title="TLS CERTIFICATES">
                  {tlsExpiry.map((c, i) => {
                    const warn = c.days_remaining != null && c.days_remaining < 14;
                    return (
                      <div key={i} style={{ display: "flex", justifyContent: "space-between", padding: "8px 0", borderBottom: "1px solid rgba(255,255,255,0.05)", fontSize: "12px" }}>
                        <span style={{ color: "#fff" }}>{c.domain}</span>
                        <span style={{ color: c.status === "no_cert" ? "var(--text-dim)" : warn ? "#fbbf24" : "#4ade80", fontWeight: "700" }}>
                          {c.status === "no_cert" ? "NOT CONFIGURED" : c.days_remaining != null ? `${c.days_remaining}d` : "Found"}
                        </span>
                      </div>
                    );
                  })}
                </InfraSection>
              )}
              {Object.keys(taskStatus).length > 0 && (
                <InfraSection title="SCHEDULED TASKS">
                  {Object.entries(taskStatus).map(([name, t]) => {
                    // Use server-side staleness: workers have different poll intervals.
                    const stale = t.status === "stale";
                    const label = t.last_tick == null ? t.status.toUpperCase() : `${stale ? "STALE" : "OK"} ${t.age_seconds ?? 0}s`;
                    return (
                      <div key={name} style={{ display: "flex", justifyContent: "space-between", padding: "8px 0", borderBottom: "1px solid rgba(255,255,255,0.05)", fontSize: "12px" }}>
                        <span style={{ color: "#fff", fontFamily: "monospace" }}>{name.replace(/_/g, " ")}</span>
                        <span style={{ color: stale ? "#fbbf24" : "#4ade80", fontSize: "10px", fontWeight: "700" }}>{label}</span>
                      </div>
                    );
                  })}
                </InfraSection>
              )}
            </div>
          )}
        </div>

        {/* Sidebar */}
        <div style={{ display: "flex", flexDirection: "column", gap: "1rem" }}>
          <div style={{ padding: "1.5rem", backgroundColor: "var(--surface)", borderRadius: "24px", border: "1px solid var(--border)", backdropFilter: "blur(10px)", display: "flex", flexDirection: "column", gap: "1rem" }}>
            <h3 style={{ color: "var(--primary)", margin: 0, fontSize: "12px", letterSpacing: "2px", fontWeight: "800" }}>OPERATIONS</h3>
            <button onClick={showDeploymentCommand} className="primary"
              style={{ width: "100%", padding: "1rem", borderRadius: "100px", fontSize: "13px", boxShadow: "0 4px 15px rgba(173,92,47,0.3)" }}>
              DEPLOYMENT COMMAND
            </button>
            <div>
              <div style={{ fontSize: "10px", color: "var(--text-dim)", letterSpacing: "1px" }}>SERVER HEALTH</div>
              <div style={{ width: "100%", height: "6px", backgroundColor: "rgba(0,0,0,0.3)", borderRadius: "100px", marginTop: "8px", overflow: "hidden" }}>
                <div style={{ width: `${cpuUsage ?? 0}%`, height: "100%", backgroundColor: (cpuUsage ?? 0) > 80 ? "#ef4444" : "var(--primary)", borderRadius: "100px", transition: "width 0.5s" }} />
              </div>
              <div style={{ display: "flex", justifyContent: "space-between", fontSize: "10px", color: "var(--text-dim)", marginTop: "6px", fontWeight: "600" }}>
                <span>CPU: {cpuUsage === null ? "unavailable" : `${cpuUsage}%`}</span><span>RAM: {ramUsage === null ? "unavailable" : `${ramUsage}%`}</span>
              </div>
            </div>
          </div>

          <div style={{ padding: "1.5rem", backgroundColor: "rgba(255,255,255,0.02)", borderRadius: "24px", border: "1px solid var(--border)" }}>
            <h4 style={{ color: "rgba(255,255,255,0.2)", margin: "0 0 16px", fontSize: "11px", letterSpacing: "1px" }}>ACTIVE NODES</h4>
            <div style={{ display: "flex", flexDirection: "column", gap: "12px", fontSize: "12px", color: "var(--text-dim)" }}>
              {nodeChecks.map(n => (
                <div key={n.label} style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                  <span>{n.label}</span>
                  <span style={{ fontSize: "10px", fontWeight: "bold", padding: "2px 8px", borderRadius: "100px",
                    backgroundColor: n.status === "online" ? "rgba(74,222,128,0.1)" : n.status === "offline" ? "rgba(239,68,68,0.1)" : "rgba(255,255,255,0.04)",
                    color: n.status === "online" ? "#4ade80" : n.status === "offline" ? "#f87171" : "var(--text-dim)",
                    border: `1px solid ${n.status === "online" ? "rgba(74,222,128,0.2)" : n.status === "offline" ? "rgba(239,68,68,0.2)" : "rgba(255,255,255,0.05)"}` }}>
                    {n.status.toUpperCase()}
                  </span>
                </div>
              ))}
            </div>
          </div>

          <div style={{ padding: "1.5rem", backgroundColor: "rgba(255,255,255,0.02)", borderRadius: "24px", border: "1px solid var(--border)" }}>
            <h4 style={{ color: "rgba(255,255,255,0.2)", margin: "0 0 16px", fontSize: "11px", letterSpacing: "1px" }}>PLATFORM WALLETS</h4>
            <div style={{ display: "flex", flexDirection: "column", gap: "12px", fontSize: "12px", color: "var(--text-dim)" }}>
              {(Object.keys(WALLET_LABELS) as WalletKey[]).map(key => (
                <WalletStatus key={key} label={WALLET_LABELS[key]} data={wallets?.[key]} warn={key === "feepayer" && fpLow} usdRate={rates.usd ?? rates.USD} />
              ))}
            </div>
          </div>

          <div style={{ padding: "1.5rem", backgroundColor: "rgba(255,255,255,0.02)", borderRadius: "24px", border: "1px solid var(--border)", flex: 1 }}>
            <h4 style={{ color: "rgba(255,255,255,0.2)", margin: "0 0 16px", fontSize: "11px", letterSpacing: "1px" }}>SOL RATES</h4>
            <div style={{ display: "flex", flexDirection: "column", gap: "12px", fontSize: "12px", color: "var(--text-dim)" }}>
              {Object.keys(rates).length === 0 && <div style={{ fontStyle: "italic", opacity: 0.5 }}>Loading…</div>}
              {Object.entries(rates).map(([cur, rate]) => (
                <div key={cur} style={{ display: "flex", justifyContent: "space-between" }}>
                  <span style={{ textTransform: "uppercase" }}>{cur}</span>
                  <span style={{ color: "var(--primary)", fontWeight: "bold" }}>{sym(cur)}{Number(rate).toFixed(2)}</span>
                </div>
              ))}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

/**
 * Heartbeat ages show staleness; null means NEVER, not zero. Nonzero failure
 * and dropped counters indicate a problem.
 */
function MetricGroupPanel({ title, group }: { title: string; group?: Record<string, number | null> }) {
  const entries = Object.entries(group ?? {});
  return (
    <div style={{ padding: "1rem 1.25rem", backgroundColor: "rgba(255,255,255,0.03)", borderRadius: "12px", border: "1px solid var(--border)" }}>
      <div style={{ fontSize: "10px", color: "var(--text-dim)", fontWeight: "800", letterSpacing: "1px", marginBottom: "12px" }}>{title}</div>
      {entries.length === 0 ? (
        <div style={{ fontSize: "11px", color: "rgba(255,255,255,0.25)" }}>No data — backend may predate these metrics.</div>
      ) : (
        <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(190px, 1fr))", gap: "10px 20px" }}>
          {entries.map(([k, v]) => {
            const isAge = k.endsWith("_age_seconds");
            const isBad = /_(failed|dropped|blocked|exhausted|rejected)_/.test(k) || k.endsWith("_failed_total");
            let color = "#fff";
            let shown: string;
            if (isAge) {
              if (v === null) { color = "#f87171"; shown = "NEVER"; }
              else { color = v > 180 ? "#f87171" : v > 90 ? "#fbbf24" : "#4ade80"; shown = `${v}s ago`; }
            } else {
              shown = v === null ? "—" : String(v);
              if (isBad && (v ?? 0) > 0) color = "#fbbf24";
            }
            return (
              <div key={k} style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
                <div style={{ fontSize: "9px", color: "var(--text-dim)", letterSpacing: "0.5px", textTransform: "uppercase" }}>{k.replace(/_/g, " ")}</div>
                <div style={{ fontSize: "17px", fontWeight: "700", color, fontVariantNumeric: "tabular-nums" }}>{shown}</div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

function MetricCard({ label, value, icon, color }: { label: string; value: string | number; icon: string; color: string }) {
  return (
    <div style={{ backgroundColor: "var(--surface)", padding: "1.5rem", borderRadius: "24px", border: "1px solid var(--border)", display: "flex", flexDirection: "column", gap: "0.5rem", position: "relative", overflow: "hidden", backdropFilter: "blur(10px)" }}>
      <div style={{ position: "absolute", top: "-10px", right: "-10px", fontSize: "48px", opacity: 0.05, filter: "grayscale(1)" }}>{icon}</div>
      <div style={{ fontSize: "10px", color: "var(--text-dim)", letterSpacing: "2px", fontWeight: "700" }}>{label}</div>
      <div style={{ fontSize: "28px", fontWeight: "800", color: "#fff" }}>{value}</div>
      <div style={{ width: "32px", height: "4px", backgroundColor: color, borderRadius: "100px" }} />
    </div>
  );
}

function WalletStatus({ label, data, warn, usdRate }: { label: string; data?: { pubkey: string; balance_sol: string; balance_lamports: number }; warn?: boolean; usdRate?: number }) {
  const usd = data && usdRate ? (data.balance_lamports / 1e9) * usdRate : null;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
      <div style={{ display: "flex", justifyContent: "space-between" }}>
        <span style={{ fontWeight: "600", color: "var(--text)" }}>{label}</span>
        <span style={{ color: warn ? "#f87171" : "var(--primary)", fontWeight: "bold" }}>
          {data ? data.balance_sol : "…"}
          {usd !== null && <span style={{ color: "var(--text-dim)", fontWeight: "normal", marginLeft: "6px" }}>(${usd.toFixed(2)})</span>}
        </span>
      </div>
      <div style={{ fontSize: "9px", fontFamily: "monospace", color: "var(--text-dim)", opacity: 0.6, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        {data ? data.pubkey : "Connecting…"}
      </div>
    </div>
  );
}

function InfraSection({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div style={{ backgroundColor: "rgba(255,255,255,0.03)", borderRadius: "12px", padding: "1rem 1.25rem", border: "1px solid var(--border)" }}>
      <div style={{ fontSize: "10px", color: "var(--text-dim)", fontWeight: "800", letterSpacing: "1px", marginBottom: "12px" }}>{title}</div>
      {children}
    </div>
  );
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
      <div style={{ fontSize: "10px", color: "var(--text-dim)" }}>{label}</div>
      <div style={{ fontSize: "16px", fontWeight: "800", color: "#fff" }}>{value}</div>
    </div>
  );
}
