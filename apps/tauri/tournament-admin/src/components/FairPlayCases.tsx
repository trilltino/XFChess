import { useCallback, useEffect, useState } from "react";
import { apiClient, type CaseDecision, type FairPlayCase } from "../services/api";
import { describeCase } from "../services/fairPlayCases";
import { ghostButtonStyle, inputStyle, Message, primaryButtonStyle } from "./tournaments/detail/ui";

/**
 * Open fair play cases: linked wallets that met for money, pairs whose games look
 * arranged, ratings that fell before a rated event. An open case holds the game's wager or
 * the event's prizes. Closing it releases that hold; a held wager is still paid through
 * Held wagers, and a player is removed from prizes from the event.
 */
export default function FairPlayCases({ onOpen }: { onOpen?: (subject: string) => void }) {
  const [cases, setCases] = useState<FairPlayCase[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [adminToken, setAdminToken] = useState("");

  const load = useCallback(async () => {
    const r = await apiClient.getFairPlayCases(true);
    if (r.ok && r.data) {
      setCases(r.data.cases);
      setError(null);
    } else {
      setError(r.error?.message || "Could not load fair play cases");
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 30_000);
    return () => clearInterval(timer);
  }, [load]);

  return (
    <div style={{ padding: "1rem 1.25rem", backgroundColor: "rgba(255,255,255,0.03)", borderRadius: "12px", border: "1px solid var(--border)" }}>
      <div style={{ fontSize: "10px", color: "var(--text-dim)", fontWeight: 800, letterSpacing: "1px", marginBottom: "8px" }}>
        OPEN FAIR PLAY CASES ({cases.length})
      </div>
      {error && <Message text={`Error: ${error}`} />}
      {cases.length === 0 ? (
        <div style={{ color: "var(--text-dim)", fontStyle: "italic", fontSize: "12px" }}>No open cases.</div>
      ) : (
        <>
          <input type="password" value={adminToken} onChange={e => setAdminToken(e.target.value)}
            placeholder="Admin token (needed to close)" aria-label="Admin token for cases"
            style={{ ...inputStyle, width: "260px", marginBottom: "0.5rem" }} />
          {cases.map(c => <Case key={c.id} item={c} adminToken={adminToken} onChanged={load} onOpen={onOpen} />)}
        </>
      )}
    </div>
  );
}

function Case({ item, adminToken, onChanged, onOpen }: { item: FairPlayCase; adminToken: string; onChanged: () => Promise<void>; onOpen?: (subject: string) => void }) {
  const subject = item.game_id ? `game:${item.game_id}` : item.tournament_id !== null ? `event:${item.tournament_id}` : null;
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);

  const close = async (decision: CaseDecision, label: string) => {
    if (!adminToken) {
      setMessage("Enter the admin token first.");
      return;
    }
    if (!window.confirm(`Case ${item.id}: ${label}? Closing it releases its hold.`)) return;
    setBusy(true);
    setMessage(null);
    const r = await apiClient.closeFairPlayCase(item.id, decision, note, adminToken);
    setBusy(false);
    setMessage(r.ok ? "Closed." : `Error: ${r.error?.message || "failed"}`);
    if (r.ok) await onChanged();
  };

  return (
    <div style={{ padding: "8px 0", borderTop: "1px solid var(--border)", fontSize: "12px" }}>
      <div style={{ color: "#fff", fontWeight: 700 }}>{describeCase(item)}</div>
      <div style={{ color: "var(--text-dim)", margin: "2px 0 6px" }}>{item.note}</div>
      <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center" }}>
        <input value={note} onChange={e => setNote(e.target.value)} placeholder="Reason for the record"
          aria-label={`Reason for case ${item.id}`} style={{ ...inputStyle, width: "220px" }} />
        <button disabled={busy} onClick={() => void close("no_action", "nothing wrong")} style={primaryButtonStyle}>NO ACTION</button>
        <button disabled={busy} onClick={() => void close("confirmed", "confirmed (act on the wager or prizes yourself)")} style={ghostButtonStyle}>CONFIRMED</button>
        {onOpen && subject && <button onClick={() => onOpen(subject)} style={ghostButtonStyle}>OPEN CASE</button>}
      </div>
      <Message text={message} />
    </div>
  );
}
