import { useCallback, useEffect, useState } from "react";
import { apiClient, type AppealDecision, type FairPlayAppeal } from "../services/api";
import { fmtTs, ghostButtonStyle, inputStyle, Message, primaryButtonStyle, shorten } from "./tournaments/detail/ui";

/** Open appeals. You read each one and decide it; the player is told. */
export default function Appeals({ onOpen }: { onOpen: (subject: string) => void }) {
  const [appeals, setAppeals] = useState<FairPlayAppeal[]>([]);

  const load = useCallback(async () => {
    const r = await apiClient.getAppeals(true);
    if (r.ok && r.data) setAppeals(r.data.appeals);
  }, []);

  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 30_000);
    return () => clearInterval(timer);
  }, [load]);

  return (
    <div style={{ padding: "1rem 1.25rem", backgroundColor: "rgba(255,255,255,0.03)", borderRadius: "12px", border: "1px solid var(--border)" }}>
      <div style={{ fontSize: "10px", color: "var(--text-dim)", fontWeight: 800, letterSpacing: "1px", marginBottom: "8px" }}>
        OPEN APPEALS ({appeals.length})
      </div>
      {appeals.length === 0 ? (
        <div style={{ color: "var(--text-dim)", fontStyle: "italic", fontSize: "12px" }}>No open appeals.</div>
      ) : appeals.map(a => <Appeal key={a.id} appeal={a} onOpen={onOpen} onDecided={load} />)}
    </div>
  );
}

function Appeal({ appeal, onOpen, onDecided }: { appeal: FairPlayAppeal; onOpen: (s: string) => void; onDecided: () => Promise<void> }) {
  const [note, setNote] = useState("");
  const [message, setMessage] = useState<string | null>(null);

  const decide = async (decision: AppealDecision, label: string) => {
    if (!window.confirm(`Appeal ${appeal.id}: ${label}? The player is told.`)) return;
    const r = await apiClient.decideAppeal(appeal.id, decision, note);
    setMessage(r.ok ? "Decided." : `Error: ${r.error?.message || "failed"}`);
    if (r.ok) await onDecided();
  };

  return (
    <div style={{ padding: "8px 0", borderTop: "1px solid var(--border)", fontSize: "12px" }}>
      <div style={{ color: "#fff", fontWeight: 700 }}>
        {appeal.subject} · {shorten(appeal.wallet)} · {fmtTs(appeal.created_at)}{" "}
        <button onClick={() => onOpen(appeal.subject)} style={{ ...ghostButtonStyle, padding: "2px 8px" }}>OPEN CASE</button>
      </div>
      <div style={{ margin: "4px 0 6px" }}>{appeal.body}</div>
      <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
        <input value={note} onChange={e => setNote(e.target.value)} placeholder="Reason for the record"
          aria-label={`Reason for appeal ${appeal.id}`} style={{ ...inputStyle, width: "220px" }} />
        <button onClick={() => void decide("decision_stands", "the decision stands")} style={primaryButtonStyle}>DECISION STANDS</button>
        <button onClick={() => void decide("decision_changed", "change the decision (make the change yourself)")} style={ghostButtonStyle}>CHANGE DECISION</button>
      </div>
      <Message text={message} />
    </div>
  );
}
