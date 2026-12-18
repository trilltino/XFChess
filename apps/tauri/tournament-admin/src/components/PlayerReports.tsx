import { useEffect, useState } from "react";
import { apiClient, type PlayerReport } from "../services/api";
import { startPolling } from "../services/poll";
import { describeReport } from "../services/playerReports";

/**
 * Reports players filed against their opponents. Each one queued the reported player's
 * recent games for a full check; the results arrive with the flagged games above.
 */
export default function PlayerReports() {
  const [reports, setReports] = useState<PlayerReport[]>([]);

  useEffect(
    () =>
      startPolling(async (active) => {
        const r = await apiClient.getPlayerReports();
        if (active() && r.ok && r.data) setReports(r.data.reports);
      }, 30000),
    [],
  );

  return (
    <div style={{ padding: "1rem 1.25rem", backgroundColor: "rgba(255,255,255,0.03)", borderRadius: "12px", border: "1px solid var(--border)" }}>
      <div style={{ fontSize: "10px", color: "var(--text-dim)", fontWeight: 800, letterSpacing: "1px", marginBottom: "8px" }}>
        PLAYER REPORTS ({reports.length})
      </div>
      {reports.length === 0 ? (
        <div style={{ color: "var(--text-dim)", fontStyle: "italic", fontSize: "12px" }}>No reports.</div>
      ) : (
        reports.map(r => (
          <div key={r.id} style={{ padding: "6px 0", borderTop: "1px solid var(--border)", fontSize: "12px" }}>
            <div style={{ color: "#fff" }}>{describeReport(r)}</div>
            {r.reason && <div style={{ color: "var(--text-dim)", marginTop: "2px" }}>“{r.reason}”</div>}
          </div>
        ))
      )}
    </div>
  );
}
