import { useCallback, useEffect, useState } from "react";
import { apiClient, type HeldPrizeEvent } from "../../services/api";
import { canApprove, describeCheck, describeReason, flaggedWallets, gamesToLookAt } from "../../services/heldPrizes";
import { ghostButtonStyle, inputStyle, Message, primaryButtonStyle } from "./detail/ui";

/**
 * Finished events whose prizes are held, with the reasons and the two decisions: pay as
 * played, or keep holding. Nothing here is ever decided automatically.
 */
export default function HeldPrizes() {
  const [events, setEvents] = useState<HeldPrizeEvent[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    const r = await apiClient.getHeldPrizeEvents();
    if (r.ok && r.data) {
      setEvents(r.data.events);
      setError(null);
    } else {
      setError(r.error?.message || "Could not load held prizes");
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 60_000);
    return () => clearInterval(timer);
  }, [load]);

  if (error) return <Message text={`Error: ${error}`} />;
  if (!events || events.length === 0) return null;

  return (
    <div style={{ padding: "1.25rem", borderRadius: "16px", background: "var(--surface)", border: "1px solid var(--accent)" }}>
      <div style={{ fontSize: "10px", fontWeight: 800, letterSpacing: "2px", color: "var(--accent)" }}>HELD PRIZES</div>
      <div style={{ fontSize: "13px", color: "var(--text-dim)", margin: "6px 0 1rem" }}>
        Players see "Results under review". Approving pays the event as played.
      </div>
      {events.map(e => <HeldEvent key={e.tournament_id} event={e} onChanged={load} />)}
    </div>
  );
}

function HeldEvent({ event, onChanged }: { event: HeldPrizeEvent; onChanged: () => Promise<void> }) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [adminToken, setAdminToken] = useState("");
  const id = event.tournament_id;

  const decide = async (approve: boolean) => {
    const what = approve ? `Approve and pay "${event.name}" as played?` : `Keep holding the prizes of "${event.name}"?`;
    if (!window.confirm(what)) return;
    setBusy(true);
    setMessage(null);
    const r = approve ? await apiClient.approvePrizeRelease(id, note) : await apiClient.keepPrizeHold(id, note);
    setBusy(false);
    setMessage(r.ok ? (approve ? "Approved: the result goes on chain and the prizes are paid." : "Kept on hold.") : `Error: ${r.error?.message || "failed"}`);
    if (r.ok) await onChanged();
  };

  const remove = async (wallet: string) => {
    if (!adminToken) {
      setMessage("Enter the admin token to remove a player.");
      return;
    }
    if (!window.confirm(`Remove ${wallet} from the prizes of "${event.name}"? The players below move up. This cannot be undone.`)) return;
    setBusy(true);
    setMessage(null);
    const r = await apiClient.removeFromPrizes(id, wallet, note, adminToken);
    setBusy(false);
    setMessage(r.ok ? `Removed ${wallet} from the prizes.` : `Error: ${r.error?.message || "failed"}`);
    if (r.ok) await onChanged();
  };

  const look = gamesToLookAt(event);
  const removed = event.removed ?? [];
  const flagged = flaggedWallets(event).filter(w => !removed.includes(w));
  return (
    <div style={{ padding: "0.75rem 0", borderTop: "1px solid var(--border)" }}>
      <div style={{ fontWeight: 800, color: "#fff" }}>
        #{id} {event.name}{event.large ? " · large" : ""}{event.release ? " · releasing" : ""}
      </div>
      <ul style={{ margin: "6px 0", paddingLeft: "1.2rem", fontSize: "12px", color: "var(--text-dim)" }}>
        {event.reasons.map((r, i) => <li key={i}>{describeReason(r)}</li>)}
      </ul>
      {look.length > 0 && (
        <div style={{ fontSize: "12px", color: "var(--text-dim)", marginBottom: "6px" }}>
          {look.map(g => <div key={g.game_id}>Game {g.game_id}: {describeCheck(g.check)}</div>)}
        </div>
      )}
      {removed.length > 0 && (
        <div style={{ fontSize: "12px", color: "var(--text-dim)", marginBottom: "6px" }}>
          Removed from the prizes: {removed.join(", ")}
        </div>
      )}
      {flagged.length > 0 && (
        <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", marginBottom: "6px" }}>
          <input type="password" value={adminToken} onChange={e => setAdminToken(e.target.value)}
            placeholder="Admin token" aria-label={`Admin token for event ${id}`} style={{ ...inputStyle, width: "160px" }} />
          {flagged.map(w => (
            <button key={w} disabled={busy} onClick={() => void remove(w)} style={ghostButtonStyle}>
              REMOVE {w.slice(0, 6)}… FROM PRIZES
            </button>
          ))}
        </div>
      )}
      <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center" }}>
        <input value={note} onChange={e => setNote(e.target.value)} placeholder="Reason (kept in the audit log)"
          aria-label={`Reason for tournament ${id}`} style={{ ...inputStyle, width: "260px" }} />
        <button disabled={busy || !canApprove(event)} onClick={() => void decide(true)} style={primaryButtonStyle}>APPROVE AND PAY</button>
        <button disabled={busy || event.kept} onClick={() => void decide(false)} style={ghostButtonStyle}>KEEP HOLDING</button>
      </div>
      <Message text={message} />
    </div>
  );
}
