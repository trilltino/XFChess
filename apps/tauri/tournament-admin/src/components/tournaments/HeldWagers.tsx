import { useCallback, useEffect, useState } from "react";
import { apiClient, type HeldWager, type WagerDecision } from "../../services/api";
import { describeWager } from "../../services/heldPrizes";
import { ghostButtonStyle, inputStyle, Message, primaryButtonStyle } from "./detail/ui";

/**
 * Wagers held on chain for a fair play decision. Nothing is paid until you decide; one
 * nobody decides pays as played after 7 days.
 */
export default function HeldWagers() {
  const [wagers, setWagers] = useState<HeldWager[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [adminToken, setAdminToken] = useState("");

  const load = useCallback(async () => {
    const r = await apiClient.getHeldWagers();
    if (r.ok && r.data) {
      setWagers(r.data.wagers);
      setError(null);
    } else {
      setError(r.error?.message || "Could not load held wagers");
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 60_000);
    return () => clearInterval(timer);
  }, [load]);

  if (error) return <Message text={`Error: ${error}`} />;
  if (!wagers || wagers.length === 0) return null;

  return (
    <div style={{ padding: "1.25rem", borderRadius: "16px", background: "var(--surface)", border: "1px solid var(--accent)" }}>
      <div style={{ fontSize: "10px", fontWeight: 800, letterSpacing: "2px", color: "var(--accent)" }}>HELD WAGERS</div>
      <div style={{ fontSize: "13px", color: "var(--text-dim)", margin: "6px 0 1rem" }}>
        Players see their game under review. Undecided wagers pay as played after 7 days.
      </div>
      <input type="password" value={adminToken} onChange={e => setAdminToken(e.target.value)}
        placeholder="Admin token (needed to decide)" aria-label="Admin token"
        style={{ ...inputStyle, width: "260px", marginBottom: "0.5rem" }} />
      {wagers.map(w => <Wager key={w.game_id} wager={w} adminToken={adminToken} onChanged={load} />)}
    </div>
  );
}

function Wager({ wager, adminToken, onChanged }: { wager: HeldWager; adminToken: string; onChanged: () => Promise<void> }) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);

  const decide = async (decision: WagerDecision, label: string) => {
    if (!adminToken) {
      setMessage("Enter the admin token first.");
      return;
    }
    if (!window.confirm(`Game ${wager.game_id}: ${label}?`)) return;
    setBusy(true);
    setMessage(null);
    const r = await apiClient.decideWager(wager.game_id, decision, note, adminToken);
    setBusy(false);
    setMessage(r.ok ? "Decided: the wager is paid on the next settlement run." : `Error: ${r.error?.message || "failed"}`);
    if (r.ok) await onChanged();
  };

  const short = (w: string) => `${w.slice(0, 6)}…`;
  return (
    <div style={{ padding: "0.75rem 0", borderTop: "1px solid var(--border)" }}>
      <div style={{ fontWeight: 800, color: "#fff" }}>Game {wager.game_id}</div>
      <div style={{ fontSize: "12px", color: "var(--text-dim)", margin: "4px 0 6px" }}>
        {describeWager(wager)} · white {short(wager.white)} · black {short(wager.black)}
      </div>
      <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center" }}>
        <input value={note} onChange={e => setNote(e.target.value)} placeholder="Reason (kept off chain)"
          aria-label={`Reason for game ${wager.game_id}`} style={{ ...inputStyle, width: "220px" }} />
        <button disabled={busy} onClick={() => void decide("as_played", "pay as played")} style={primaryButtonStyle}>PAY AS PLAYED</button>
        <button disabled={busy} onClick={() => void decide("white", "award the wager to white")} style={ghostButtonStyle}>TO WHITE</button>
        <button disabled={busy} onClick={() => void decide("black", "award the wager to black")} style={ghostButtonStyle}>TO BLACK</button>
        <button disabled={busy} onClick={() => void decide("draw", "settle as a draw")} style={ghostButtonStyle}>DRAW</button>
      </div>
      <Message text={message} />
    </div>
  );
}
