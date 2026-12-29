import { useEffect, useState } from "react";
import { apiClient, type CaseFile, type EarlierGame, type FairPlayMessage } from "../services/api";
import { boardFromFen, moveRows, START_FEN } from "../services/caseFile";
import { fmtUsdc } from "../services/usdc";
import { caseKind } from "../services/fairPlayCases";
import { fmtTs, ghostButtonStyle, inputStyle, Message, primaryButtonStyle, shorten } from "./tournaments/detail/ui";

const card: React.CSSProperties = {
  padding: "1rem 1.25rem",
  backgroundColor: "rgba(255,255,255,0.03)",
  borderRadius: "12px",
  border: "1px solid var(--border)",
};
const title: React.CSSProperties = { fontSize: "10px", color: "var(--text-dim)", fontWeight: 800, letterSpacing: "1px", marginBottom: "8px" };

/**
 * The case screen: a game's board, moves, clock and engine view, both players' earlier
 * games and links, and everything said about it; or an event's games and cases. Open it
 * with a subject such as game:123 or event:4.
 */
export default function CaseScreen({ subject, onSubject }: { subject: string; onSubject: (s: string) => void }) {
  const [input, setInput] = useState(subject);
  const [file, setFile] = useState<CaseFile | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = async (s: string) => {
    if (!s) return;
    const r = await apiClient.getCaseFile(s);
    if (r.ok && r.data) {
      setFile(r.data);
      setError(null);
    } else {
      setFile(null);
      setError(r.error?.message || "Could not open that case");
    }
  };

  useEffect(() => {
    setInput(subject);
    void load(subject);
  }, [subject]);

  return (
    <div style={card}>
      <div style={title}>CASE SCREEN</div>
      <div style={{ display: "flex", gap: "8px", marginBottom: "0.75rem" }}>
        <input value={input} onChange={e => setInput(e.target.value)} placeholder="game:123 or event:4"
          aria-label="Case subject" style={{ ...inputStyle, width: "220px" }} />
        <button onClick={() => onSubject(input.trim())} style={primaryButtonStyle}>OPEN</button>
        {file && <button onClick={() => void load(subject)} style={ghostButtonStyle}>REFRESH</button>}
      </div>
      {error && <Message text={`Error: ${error}`} />}
      {file && file.game_id !== undefined && <GameFile file={file} />}
      {file && file.tournament_id !== undefined && <EventFile file={file} onSubject={onSubject} />}
      {file && <Thread file={file} onSent={() => load(subject)} />}
    </div>
  );
}

function GameFile({ file }: { file: CaseFile }) {
  const moves = file.moves ?? [];
  const rows = moveRows(moves, file.evals);
  const [at, setAt] = useState(moves.length);
  useEffect(() => setAt(moves.length), [moves.length]);
  const fen = at === 0 ? START_FEN : moves[at - 1]?.fen_after;
  const board = boardFromFen(fen);
  const r = file.result;
  const players = (file.players ?? []) as { wallet: string; earlier_games: EarlierGame[] }[];

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "0.75rem", fontSize: "12px" }}>
      {r && (
        <div>
          White {shorten(r.white)} ({r.white_elo}) · Black {shorten(r.black)} ({r.black_elo}) ·{" "}
          {r.winner ? `won by ${r.winner === r.white ? "white" : "black"}` : "draw"} · {r.plies} half-moves
          {r.stake_units > 0 && ` · ${fmtUsdc(r.stake_units)} each`}
          {r.tournament_id !== null && ` · event ${r.tournament_id}`}
        </div>
      )}
      {file.hold && <div>Held on chain ({file.hold.reason}) since {fmtTs(file.hold.held_at)}{file.hold.decision ? ` · decided: ${file.hold.decision}` : ""}</div>}
      {file.links && file.links.length > 0 && <div style={{ color: "var(--accent)" }}>Links between the players: {file.links.join(", ").replace(/_/g, " ")}</div>}
      {(file.verdicts ?? []).map(v => (
        <div key={v.engine} style={{ color: "var(--text-dim)" }}>
          {v.engine}: white {v.white.verdict} ({v.white.score.toFixed(2)}), black {v.black.verdict} ({v.black.score.toFixed(2)})
        </div>
      ))}
      <div style={{ display: "flex", gap: "1rem", flexWrap: "wrap" }}>
        <div>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(8, 28px)", border: "1px solid var(--border)" }}>
            {board.flatMap((row, y) => row.map((piece, x) => (
              <div key={`${y}-${x}`} style={{ width: 28, height: 28, display: "flex", alignItems: "center", justifyContent: "center",
                fontSize: "20px", background: (x + y) % 2 === 0 ? "#cbb994" : "#7a5c3e", color: "#111" }}>{piece}</div>
            )))}
          </div>
          <div style={{ display: "flex", gap: "4px", marginTop: "6px" }}>
            <button onClick={() => setAt(0)} style={ghostButtonStyle}>|&lt;</button>
            <button onClick={() => setAt(Math.max(0, at - 1))} style={ghostButtonStyle}>&lt;</button>
            <button onClick={() => setAt(Math.min(moves.length, at + 1))} style={ghostButtonStyle}>&gt;</button>
            <button onClick={() => setAt(moves.length)} style={ghostButtonStyle}>&gt;|</button>
          </div>
        </div>
        <div style={{ maxHeight: 300, overflowY: "auto", flex: 1, minWidth: 260 }}>
          <table style={{ width: "100%", borderCollapse: "collapse" }}>
            <thead><tr style={{ color: "var(--text-dim)", textAlign: "left" }}><th>#</th><th>Move</th><th>Time</th><th>Loss</th><th>Engine 1st</th><th>Left window</th></tr></thead>
            <tbody>
              {rows.map((m, i) => (
                <tr key={m.ply} onClick={() => setAt(i + 1)} style={{ cursor: "pointer", background: i + 1 === at ? "rgba(255,255,255,0.08)" : undefined }}>
                  <td>{Math.floor(i / 2) + 1}{m.side === "white" ? "." : "…"}</td>
                  <td>{m.move}</td>
                  <td>{m.think}</td>
                  <td>{m.loss ?? "–"}</td>
                  <td>{m.engineFirst === null ? "–" : m.engineFirst ? "yes" : ""}</td>
                  <td>{m.leftWindow ? "yes" : ""}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>
      {players.map(p => (
        <div key={p.wallet}>
          <div style={title}>EARLIER GAMES OF {shorten(p.wallet)}</div>
          {p.earlier_games.length === 0 ? <div style={{ color: "var(--text-dim)" }}>None recorded.</div> : p.earlier_games.map(g => (
            <div key={g.game_id} style={{ color: g.verdict && g.verdict !== "Clean" ? "var(--accent)" : undefined }}>
              Game {g.game_id}: {g.result} vs {shorten(g.opponent)} · {g.plies} half-moves
              {g.stake_units > 0 && ` · ${fmtUsdc(g.stake_units)}`}{g.tournament_id !== null && ` · event ${g.tournament_id}`} · {g.verdict ?? "not checked"}
            </div>
          ))}
        </div>
      ))}
      {file.cases.length > 0 && (
        <div>
          <div style={title}>CASES</div>
          {file.cases.map(c => <div key={c.id}>{caseKind(c.kind)} ({c.status}{c.decision ? `: ${c.decision}` : ""}) · {c.note}</div>)}
        </div>
      )}
    </div>
  );
}

function EventFile({ file, onSubject }: { file: CaseFile; onSubject: (s: string) => void }) {
  return (
    <div style={{ fontSize: "12px", display: "flex", flexDirection: "column", gap: "4px" }}>
      <div style={{ fontWeight: 700 }}>{file.name ?? `Event ${file.tournament_id}`}</div>
      {(file.removed ?? []).length > 0 && <div>Removed from prizes: {(file.removed ?? []).map(shorten).join(", ")}</div>}
      {(file.games ?? []).map(g => (
        <div key={g.game_id}>
          <button onClick={() => onSubject(`game:${g.game_id}`)} style={{ ...ghostButtonStyle, padding: "2px 8px" }}>Game {g.game_id}</button>{" "}
          {g.check.result.replace(/_/g, " ")}
        </div>
      ))}
      {file.cases.map(c => <div key={c.id}>{caseKind(c.kind)} ({c.status}) · {c.note}</div>)}
    </div>
  );
}

function Thread({ file, onSent }: { file: CaseFile; onSent: () => Promise<void> }) {
  const wallets = Array.from(new Set([
    ...(file.result ? [file.result.white, file.result.black] : []),
    ...(file.hold ? [file.hold.white, file.hold.black] : []),
    ...file.messages.map(m => m.wallet),
    ...file.cases.flatMap(c => c.wallets),
  ]));
  const [to, setTo] = useState(wallets[0] ?? "");
  const [body, setBody] = useState("");
  const [message, setMessage] = useState<string | null>(null);

  const send = async () => {
    if (!to || !body.trim()) return;
    const r = await apiClient.messagePlayer(file.subject, to, body);
    setMessage(r.ok ? "Sent." : `Error: ${r.error?.message || "failed"}`);
    if (r.ok) {
      setBody("");
      await onSent();
    }
  };

  const line = (m: FairPlayMessage) =>
    `${fmtTs(m.created_at)} · ${m.author === "player" ? `${shorten(m.wallet)} wrote` : `to ${shorten(m.wallet)}`}${m.kind === "decision" ? " (decision)" : ""}`;

  return (
    <div style={{ marginTop: "0.75rem", fontSize: "12px" }}>
      <div style={title}>MESSAGES AND APPEALS</div>
      {file.messages.length === 0 && file.appeals.length === 0 && <div style={{ color: "var(--text-dim)" }}>Nothing said yet.</div>}
      {file.messages.map(m => (
        <div key={m.id} style={{ padding: "4px 0", borderTop: "1px solid var(--border)" }}>
          <div style={{ color: "var(--text-dim)" }}>{line(m)}</div>
          <div>{m.body}</div>
        </div>
      ))}
      {file.appeals.map(a => (
        <div key={a.id} style={{ padding: "4px 0", borderTop: "1px solid var(--border)" }}>
          <div style={{ color: "var(--accent)" }}>Appeal by {shorten(a.wallet)}, {fmtTs(a.created_at)} · {a.status.replace(/_/g, " ")}</div>
          <div>{a.body}</div>
          {a.decision_note && <div style={{ color: "var(--text-dim)" }}>Note: {a.decision_note}</div>}
        </div>
      ))}
      {wallets.length > 0 && (
        <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", marginTop: "6px" }}>
          <select value={to} onChange={e => setTo(e.target.value)} aria-label="Message to" style={inputStyle}>
            {wallets.map(w => <option key={w} value={w}>{shorten(w)}</option>)}
          </select>
          <input value={body} onChange={e => setBody(e.target.value)} placeholder="Message to the player (they see it in the game)"
            aria-label="Message" style={{ ...inputStyle, flex: 1, minWidth: 240 }} />
          <button onClick={() => void send()} style={primaryButtonStyle}>SEND</button>
        </div>
      )}
      <Message text={message} />
    </div>
  );
}
