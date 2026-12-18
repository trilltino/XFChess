import { useEffect, useState } from "react";
import { apiClient } from "../services/api";
import { useAuth } from "../hooks/useAuth";
import { startPolling } from "../services/poll";
import Appeals from "./Appeals";
import CaseScreen from "./CaseScreen";
import FairPlayCases from "./FairPlayCases";
import PlayerReports from "./PlayerReports";

interface Report {
  game_id: number;
  white: string;
  black: string;
  suspect: string;
  verdict: string;
  wager: string;
  score: number;
  reason: string;
  status: string;
  created_at?: number;
  assigned_to?: string;
}

const card: React.CSSProperties = {
  padding: "1rem 1.25rem",
  backgroundColor: "rgba(255,255,255,0.03)",
  borderRadius: "12px",
  border: "1px solid var(--border)",
};
const cardTitle: React.CSSProperties = { fontSize: "10px", color: "var(--text-dim)", fontWeight: 800, letterSpacing: "1px" };
const field: React.CSSProperties = {
  background: "rgba(255,255,255,0.06)",
  border: "1px solid var(--border)",
  color: "#fff",
  borderRadius: "8px",
  padding: "6px 10px",
  fontSize: "12px",
};

/** Games the anti-cheat flagged, and recorded IP bans. */
export default function Moderation() {
  const { authState } = useAuth();
  const [caseSubject, setCaseSubject] = useState("");
  const [reports, setReports] = useState<Report[]>([]);
  const [ipBanInput, setIpBanInput] = useState({ ip: "", reason: "" });
  const [ipBanMsg, setIpBanMsg] = useState<string | null>(null);
  const [assigningDispute, setAssigningDispute] = useState<number | null>(null);
  const [assignedMsg, setAssignedMsg] = useState<Record<number, string>>({});
  const [disputeAdminToken, setDisputeAdminToken] = useState("");
  const [resolutionNotes, setResolutionNotes] = useState<Record<number, string>>({});
  const [resolvingDispute, setResolvingDispute] = useState<number | null>(null);
  const [resolvedMsg, setResolvedMsg] = useState<Record<number, string>>({});

  const loadReports = async () => {
    const r = await apiClient.getAntiCheatReports();
    if (r.ok && r.data) setReports(r.data.reports);
  };

  useEffect(
    () =>
      startPolling(async (active) => {
        const r = await apiClient.getAntiCheatReports();
        if (active() && r.ok && r.data) setReports(r.data.reports);
      }, 10000),
    [authState.backend_url],
  );

  const handleIpBan = async () => {
    if (!ipBanInput.ip || !ipBanInput.reason) return;
    const r = await apiClient.ipBan(ipBanInput.ip, ipBanInput.reason);
    setIpBanMsg(r.ok ? `Recorded ${ipBanInput.ip}.` : `Error: ${r.error?.message}`);
    if (r.ok) setIpBanInput({ ip: "", reason: "" });
  };

  const handleAssignDispute = async (gameId: number) => {
    setAssigningDispute(gameId);
    const r = await apiClient.assignDispute(gameId, "admin");
    setAssignedMsg((prev) => ({ ...prev, [gameId]: r.ok ? "Assigned to you." : `Error: ${r.error?.message}` }));
    setAssigningDispute(null);
    await loadReports();
  };

  // refund awards the victim a win; winner dismisses a false positive and preserves the outcome.
  const resolveDispute = async (report: Report, action: "refund" | "winner") => {
    const note = resolutionNotes[report.game_id]?.trim();
    if (!disputeAdminToken || !note) {
      setResolvedMsg((prev) => ({ ...prev, [report.game_id]: "Error: admin token and a resolution note are both required." }));
      return;
    }
    const victimIsWhite = report.suspect === report.black;
    const decision = action === "winner" ? "DISMISS" : victimIsWhite ? "WHITE_WINS" : "BLACK_WINS";
    setResolvingDispute(report.game_id);
    const r = await apiClient.resolveDispute(report.game_id, decision, note, report.white, report.black, disputeAdminToken);
    if (r.ok && r.data) {
      const txSig = r.data.tx_sig;
      setResolvedMsg((prev) => ({ ...prev, [report.game_id]: `Resolved (${decision}). Tx: ${txSig}` }));
      await loadReports();
    } else {
      setResolvedMsg((prev) => ({ ...prev, [report.game_id]: `Error: ${r.error?.message}` }));
    }
    setResolvingDispute(null);
  };

  const now = Date.now() / 1000;

  return (
    <div style={{ padding: "1.5rem", display: "flex", flexDirection: "column", gap: "1.5rem" }}>
      <div style={{ ...cardTitle, fontSize: "11px" }}>
        FLAGGED GAMES ({reports.length})
      </div>

      <CaseScreen subject={caseSubject} onSubject={setCaseSubject} />
      <FairPlayCases onOpen={setCaseSubject} />
      <Appeals onOpen={setCaseSubject} />
      <PlayerReports />

      <div style={card}>
        <div style={{ ...cardTitle, marginBottom: "10px" }}>DISPUTE RESOLUTION — 2ND FACTOR</div>
        <input
          value={disputeAdminToken}
          onChange={(e) => setDisputeAdminToken(e.target.value)}
          type="password"
          placeholder="ADMIN_TOKEN (required to resolve any dispute below)…"
          style={{ ...field, width: "100%", boxSizing: "border-box" }}
        />
      </div>

      {reports.length === 0 ? (
        <div style={{ color: "var(--text-dim)", fontStyle: "italic" }}>No games flagged for review.</div>
      ) : (
        reports.map((r) => {
          const openSecs = now - (r.created_at ?? now);
          const openHrs = Math.floor(openSecs / 3600);
          const stale = openHrs >= 48;
          return (
            <div
              key={r.game_id}
              style={{
                backgroundColor: "rgba(239,68,68,0.05)",
                border: `1px solid ${stale ? "rgba(251,191,36,0.4)" : "rgba(239,68,68,0.2)"}`,
                borderRadius: "12px",
                padding: "1.25rem",
                display: "flex",
                flexDirection: "column",
                gap: "0.75rem",
              }}
            >
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start" }}>
                <div>
                  <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                    <span style={{ color: "#fff", fontWeight: "bold", fontSize: "16px" }}>Game #{r.game_id}</span>
                    <span
                      style={{
                        backgroundColor: r.verdict === "Flag" ? "#ef4444" : "#f59e0b",
                        color: "#fff",
                        padding: "2px 8px",
                        borderRadius: "8px",
                        fontSize: "10px",
                        fontWeight: "bold",
                      }}
                    >
                      {r.verdict.toUpperCase()}
                    </span>
                    {stale && (
                      <span
                        style={{
                          backgroundColor: "rgba(251,191,36,0.2)",
                          color: "#fbbf24",
                          padding: "2px 8px",
                          borderRadius: "8px",
                          fontSize: "10px",
                          fontWeight: "bold",
                        }}
                      >
                        {openHrs}H OLD
                      </span>
                    )}
                  </div>
                  <div style={{ color: "var(--text-dim)", fontSize: "12px", marginTop: "4px" }}>
                    Wager: <span style={{ color: "#4ade80" }}>{r.wager}</span> · Status: {r.status}
                    {r.assigned_to && <span style={{ color: "var(--accent)", marginLeft: "8px" }}>Assigned: {r.assigned_to}</span>}
                  </div>
                </div>
                <div style={{ textAlign: "right" }}>
                  <div style={{ fontSize: "12px" }}>
                    Suspect: <strong style={{ color: "#ef4444" }}>{r.suspect}</strong>
                  </div>
                  <div style={{ fontSize: "11px", fontFamily: "monospace", color: "var(--text-dim)" }}>
                    {(r.score * 100).toFixed(0)}% match
                  </div>
                  <div style={{ fontSize: "10px", color: "var(--text-dim)" }}>{openHrs > 0 ? `${openHrs}h ago` : "just now"}</div>
                </div>
              </div>
              <div
                style={{
                  background: "rgba(0,0,0,0.3)",
                  padding: "10px",
                  borderRadius: "8px",
                  fontSize: "12px",
                  fontFamily: "monospace",
                  color: "var(--text-dim)",
                }}
              >
                {r.reason}
              </div>
              {assignedMsg[r.game_id] && <div style={{ fontSize: "11px", color: "#4ade80" }}>{assignedMsg[r.game_id]}</div>}
              <input
                value={resolutionNotes[r.game_id] ?? ""}
                onChange={(e) => setResolutionNotes((prev) => ({ ...prev, [r.game_id]: e.target.value }))}
                placeholder="Resolution note (required, emailed to both players)…"
                style={field}
              />
              {resolvedMsg[r.game_id] && (
                <div
                  style={{
                    fontSize: "11px",
                    color: resolvedMsg[r.game_id].startsWith("Error") ? "#f87171" : "#4ade80",
                    wordBreak: "break-all",
                  }}
                >
                  {resolvedMsg[r.game_id]}
                </div>
              )}
              <div style={{ display: "flex", gap: "8px", justifyContent: "flex-end" }}>
                {!r.assigned_to && (
                  <button
                    onClick={() => handleAssignDispute(r.game_id)}
                    disabled={assigningDispute === r.game_id}
                    style={{
                      background: "transparent",
                      border: "1px solid var(--border)",
                      color: "var(--text-dim)",
                      padding: "6px 12px",
                      borderRadius: "6px",
                      fontSize: "12px",
                      cursor: "pointer",
                    }}
                  >
                    {assigningDispute === r.game_id ? "…" : "Assign to me"}
                  </button>
                )}
                <button
                  onClick={() => resolveDispute(r, "winner")}
                  disabled={resolvingDispute === r.game_id}
                  style={{
                    background: "transparent",
                    border: "1px solid var(--border)",
                    color: "var(--text)",
                    padding: "6px 12px",
                    borderRadius: "6px",
                    fontSize: "12px",
                    cursor: "pointer",
                  }}
                >
                  {resolvingDispute === r.game_id ? "…" : "False Positive (dismiss)"}
                </button>
                <button
                  onClick={() => resolveDispute(r, "refund")}
                  disabled={resolvingDispute === r.game_id}
                  style={{
                    background: "#ef4444",
                    border: "none",
                    color: "#fff",
                    padding: "6px 12px",
                    borderRadius: "6px",
                    fontSize: "12px",
                    fontWeight: "bold",
                    cursor: "pointer",
                  }}
                >
                  {resolvingDispute === r.game_id ? "…" : "Award Win to Victim"}
                </button>
              </div>
            </div>
          );
        })
      )}

      <div style={card}>
        <div style={{ ...cardTitle, marginBottom: "4px" }}>IP BAN</div>
        <div style={{ fontSize: "10px", color: "var(--text-dim)", marginBottom: "10px", fontStyle: "italic" }}>
          Recorded here for reference only — not yet enforced at the network layer (no request-blocking middleware is wired up).
        </div>
        <div style={{ display: "flex", gap: "8px" }}>
          <input
            value={ipBanInput.ip}
            onChange={(e) => setIpBanInput((p) => ({ ...p, ip: e.target.value }))}
            placeholder="IP address…"
            style={{ ...field, flex: 1 }}
          />
          <input
            value={ipBanInput.reason}
            onChange={(e) => setIpBanInput((p) => ({ ...p, reason: e.target.value }))}
            placeholder="Reason…"
            style={{ ...field, flex: 2 }}
          />
          <button
            onClick={handleIpBan}
            style={{
              padding: "6px 14px",
              borderRadius: "8px",
              backgroundColor: "#ef4444",
              color: "#fff",
              border: "none",
              fontSize: "12px",
              fontWeight: 700,
              cursor: "pointer",
            }}
          >
            BAN IP
          </button>
        </div>
        {ipBanMsg && (
          <div style={{ marginTop: "6px", fontSize: "11px", color: ipBanMsg.startsWith("Error") ? "#f87171" : "#4ade80" }}>
            {ipBanMsg}
          </div>
        )}
      </div>
    </div>
  );
}
