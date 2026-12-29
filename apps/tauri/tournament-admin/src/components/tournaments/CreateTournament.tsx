import { useEffect, useState } from "react";
import { apiClient, type CreateTournamentRequest } from "../../services/api";
import { fmtUsdc, isUsdcAmount, parseUsdc } from "../../services/usdc";

interface CreateTournamentProps {
  initialConfig?: CreateTournamentRequest;
  /** Receives the backend-assigned id of the new tournament. */
  onTournamentCreated: (tournamentId: number) => void;
  onCancel: () => void;
}

const STEPS = ["Basics", "Money", "Rules", "Review"] as const;
const BASE58_ADDRESS = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const CAPACITIES = [2, 4, 8, 16, 32, 64, 128, 256] as const;

export const suggestedName = (format: CreateTournamentRequest["format"], maxPlayers: number, swissRounds?: number) =>
  `${maxPlayers}-player ${format === "Swiss" ? `Swiss ${swissRounds || 5}-round` : "Single-elimination"}`;

/** Swiss rounds a field can play before two players must meet again. In an odd field each
 *  player sits out once, so it gets one round more: 3 players play 3 rounds, 4 play 3. */
export const roundsWithoutRematch = (players: number): number =>
  Math.max(1, players % 2 === 1 ? players : players - 1);

/** Five rounds, or fewer when a full field cannot play five without a rematch. */
export const defaultRoundsFor = (capacity: number): number => Math.min(5, roundsWithoutRematch(capacity));

// Mirrors the backend's default splits (signing/routes/tournament.rs) so a
// 2-player tournament never advertises a 3rd-place share it can't pay out.
const defaultSharesFor = (maxPlayers: number): CreateTournamentRequest["prize_shares"] => {
  if (maxPlayers <= 2) return [7000, 3000, 0, 0, 0, 0, 0, 0, 0, 0];
  if (maxPlayers <= 64) return [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0];
  if (maxPlayers === 128) return [5000, 2500, 1500, 500, 500, 0, 0, 0, 0, 0];
  return [4000, 2000, 1200, 800, 600, 400, 300, 200, 200, 300];
};

export default function CreateTournament({ onTournamentCreated, onCancel, initialConfig }: CreateTournamentProps) {
  const [step, setStep] = useState(0);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState("");
  const [preflight, setPreflight] = useState<{ cost: any; wallet: any } | null>(null);
  const [preflightLoading, setPreflightLoading] = useState(false);

  const [form, setForm] = useState<CreateTournamentRequest>(() => initialConfig ?? {
    name: "",
    max_players: 16,
    format: "SingleElimination",
    swiss_rounds: 5,
    prize_shares: defaultSharesFor(16),
    winner_takes_all: false,
    kyc_required: false,
  });
  const [prizeEnabled, setPrizeEnabled] = useState(Boolean(initialConfig?.usdc_prize));
  // Null while the typed fee is not an amount.
  const entryUnits = form.entry_fee?.trim() ? parseUsdc(form.entry_fee) : 0;
  const paid = (entryUnits ?? 0) > 0;
  const hasPrize = prizeEnabled || paid;

  useEffect(() => {
    if (step !== STEPS.length - 1) return;
    let cancelled = false;
    setPreflightLoading(true);
    Promise.all([
      apiClient.predictTournamentCost({ max_players: form.max_players, format: form.format, average_moves: 40 }),
      apiClient.getOperatorAffordability(),
    ]).then(([cost, wallet]) => {
      if (!cancelled) setPreflight({ cost: cost.ok ? cost.data : null, wallet: wallet.ok ? wallet.data : null });
    }).finally(() => { if (!cancelled) setPreflightLoading(false); });
    return () => { cancelled = true; };
  }, [step, form.max_players, form.format]);

  const set = <K extends keyof CreateTournamentRequest>(field: K, value: CreateTournamentRequest[K]) =>
    setForm(prev => ({ ...prev, [field]: value }));

  const setCapacity = (capacity: number) => setForm(prev => {
    const untouched = JSON.stringify(prev.prize_shares) === JSON.stringify(defaultSharesFor(prev.max_players));
    const roundsUntouched = prev.swiss_rounds === defaultRoundsFor(prev.max_players);
    return {
      ...prev,
      max_players: capacity as CreateTournamentRequest["max_players"],
      prize_shares: untouched ? defaultSharesFor(capacity) : prev.prize_shares,
      swiss_rounds: roundsUntouched ? defaultRoundsFor(capacity) : prev.swiss_rounds,
      min_players: prev.min_players && prev.min_players > capacity ? capacity : prev.min_players,
    };
  });

  const name = form.name.trim() || suggestedName(form.format, form.max_players, form.swiss_rounds);
  // The smallest field a Swiss event can start with; the backend's default minimum is 8.
  const smallestField = form.min_players ?? Math.min(form.max_players, 8);
  const workingCapital = preflight?.cost?.working_capital_lamports ?? 0;
  const affordable = Boolean(preflight?.cost && preflight?.wallet && preflight.wallet.balance_lamports >= workingCapital);

  // Why the current step cannot continue, or null.
  const blocker = ((): string | null => {
    switch (step) {
      case 0:
        if (form.format === "Swiss" && (!form.swiss_rounds || form.swiss_rounds < 1)) return "Swiss needs at least one round.";
        if (form.min_players != null && (form.min_players < 2 || form.min_players > form.max_players)) return "Minimum players must be between 2 and the capacity.";
        return null;
      case 1:
        if (entryUnits == null) return "Enter the entry fee in USDC, with at most two decimals.";
        if (prizeShareTotalBps(form.prize_shares) > 10000) return "Prize split exceeds 100%.";
        if (hasPrize) {
          if (!BASE58_ADDRESS.test(form.usdc_sponsor?.trim() ?? "")) return "Enter the sponsor's wallet address.";
          if (!isUsdcAmount(form.usdc_prize ?? "")) return "Enter the prize in USDC, with at most two decimals.";
        }
        return null;
      case 3:
        if (preflightLoading) return "Checking costs…";
        if (!preflight?.cost || !preflight?.wallet) return "Cost and wallet checks are unavailable; creation is blocked until they succeed.";
        if (!affordable) return "The server wallet cannot cover the network costs.";
        return null;
      default:
        return null;
    }
  })();

  const submit = async () => {
    if (blocker) return;
    setSubmitting(true);
    setError("");
    try {
      const { tournament_id: _ignored, entry_fee: _fee, usdc_sponsor: _sponsor, usdc_prize: _usdc, ...config } = form;
      const created = await apiClient.createTournament({
        ...config,
        ...(paid ? { entry_fee: form.entry_fee?.trim() } : {}),
        ...(hasPrize ? {
          usdc_sponsor: form.usdc_sponsor?.trim(),
          usdc_prize: form.usdc_prize?.trim(),
        } : {}),
        name,
        min_players: form.format === "Swiss" ? form.min_players : undefined,
      });
      if (!created.ok || !created.data) {
        setError(created.error?.message || "Failed to create tournament");
        return;
      }
      onTournamentCreated(Number(created.data.tournament_id));
    } catch {
      setError("Network error creating tournament");
    } finally {
      setSubmitting(false);
    }
  };

  const steps = [
    // Basics
    <>
      <div>
        <label style={labelStyle}>NAME</label>
        <input value={form.name} onChange={e => set("name", e.target.value)} placeholder={suggestedName(form.format, form.max_players, form.swiss_rounds)} style={inputStyle} aria-label="Tournament name" />
        <Hint>Leave blank to use the suggested name. The tournament ID is assigned automatically.</Hint>
      </div>
      <div>
        <label style={labelStyle}>FORMAT</label>
        <div style={{ display: "flex", gap: "8px" }}>
          {(["SingleElimination", "Swiss"] as const).map(f => (
            <button key={f} type="button" onClick={() => set("format", f)} style={choiceStyle(form.format === f)}>
              {f === "Swiss" ? "SWISS" : "SINGLE ELIMINATION"}
            </button>
          ))}
        </div>
        <Hint>{form.format === "Swiss"
          ? "Everyone plays every round; the best score wins. Starts once the minimum has joined."
          : "Knock-out bracket. Starts automatically the moment it is full."}</Hint>
      </div>
      <div style={{ display: "grid", gridTemplateColumns: form.format === "Swiss" ? "1fr 1fr 1fr" : "1fr", gap: "1rem" }}>
        <div>
          <label style={labelStyle}>{form.format === "Swiss" ? "CAPACITY" : "BRACKET SIZE"}</label>
          <select value={form.max_players} onChange={e => setCapacity(parseInt(e.target.value, 10))} style={inputStyle} aria-label="Capacity">
            {CAPACITIES.map(c => <option key={c} value={c}>{c} players</option>)}
          </select>
        </div>
        {form.format === "Swiss" && <>
          <div>
            <label style={labelStyle}>ROUNDS</label>
            <input type="number" min={1} max={20} value={form.swiss_rounds ?? 5} onChange={e => set("swiss_rounds", parseInt(e.target.value, 10) || undefined)} style={inputStyle} aria-label="Rounds" />
          </div>
          <div>
            <label style={labelStyle}>START AT (MIN PLAYERS)</label>
            <input type="number" min={2} max={form.max_players} value={form.min_players ?? ""} placeholder={String(Math.min(form.max_players, 8))}
              onChange={e => set("min_players", e.target.value ? parseInt(e.target.value, 10) : undefined)} style={inputStyle} aria-label="Minimum players" />
          </div>
        </>}
      </div>
      {form.format === "Swiss" && (form.swiss_rounds ?? 0) > roundsWithoutRematch(smallestField) &&
        <Hint>{`If ${smallestField} players start, the rounds after round ${roundsWithoutRematch(smallestField)} are rematches.`}</Hint>}
    </>,

    // Money
    <>
      <div>
        <label style={labelStyle}>ENTRY FEE (USDC)</label>
        <input type="text" inputMode="decimal" value={form.entry_fee ?? ""} onChange={e => set("entry_fee", e.target.value || undefined)}
          placeholder="Leave blank for a free tournament" style={inputStyle} aria-label="Entry fee in USDC" />
        <Hint>Each player pays this to join. The fees go to the organiser when it starts, and back to the players if it is cancelled.</Hint>
      </div>
      <label style={{ ...labelStyle, display: "flex", alignItems: "center", cursor: "pointer" }}>
        <input type="checkbox" checked={form.winner_takes_all} onChange={e => set("winner_takes_all", e.target.checked)} style={{ marginRight: "0.75rem", accentColor: "var(--primary)" }} />
        WINNER TAKES ALL
      </label>
      {!form.winner_takes_all && (
        <div>
          <label style={labelStyle}>PRIZE SPLIT (%)</label>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(5, 1fr)", gap: "0.75rem" }}>
            {[0, 1, 2, 3, 4].map(i => (
              <input key={i} type="number" step="0.01" min="0" max="100" aria-label={`Rank ${i + 1} share`}
                value={bpsToPercentInput(form.prize_shares?.[i] ?? 0)}
                onChange={e => {
                  const shares = [...(form.prize_shares ?? defaultSharesFor(form.max_players)!)] as NonNullable<CreateTournamentRequest["prize_shares"]>;
                  shares[i] = percentInputToBps(e.target.value);
                  set("prize_shares", shares);
                }}
                style={{ ...inputStyle, padding: "0.5rem" }} placeholder={`#${i + 1}`} />
            ))}
          </div>
          <Hint>Ranks 1–5. Total {(prizeShareTotalBps(form.prize_shares) / 100).toFixed(2)}%; the remainder goes back to the sponsor.</Hint>
        </div>
      )}
      <label style={{ ...labelStyle, display: "flex", alignItems: "center", cursor: "pointer" }}>
        <input type="checkbox" checked={hasPrize} disabled={paid} onChange={e => setPrizeEnabled(e.target.checked)} style={{ marginRight: "0.75rem", accentColor: "var(--primary)" }} />
        SPONSORED PRIZE{paid ? " — REQUIRED WITH AN ENTRY FEE" : ""}
      </label>
      {hasPrize && <>
        <div>
          <label style={labelStyle}>SPONSOR WALLET</label>
          <input value={form.usdc_sponsor ?? ""} onChange={e => set("usdc_sponsor", e.target.value)} placeholder="The wallet that puts up the USDC" style={inputStyle} aria-label="Sponsor wallet" />
          <Hint>Only this wallet can fund the prize. If the tournament is cancelled, the USDC goes back to it, as does any share nobody wins.</Hint>
        </div>
        <div>
          <label style={labelStyle}>PRIZE (USDC)</label>
          <input type="text" inputMode="decimal" value={form.usdc_prize ?? ""} onChange={e => set("usdc_prize", e.target.value)} placeholder="500" style={inputStyle} aria-label="Prize in USDC" />
        </div>
        <Hint>Split as above and paid to winners automatically. Registration stays closed until the sponsor funds it from the tournament page.</Hint>
      </>}
    </>,

    // Rules
    <>
      <div>
        <label style={labelStyle}>ELO RANGE (OPTIONAL)</label>
        <div style={{ display: "flex", gap: "1rem" }}>
          <input type="number" value={form.elo_min ?? ""} onChange={e => set("elo_min", e.target.value ? parseInt(e.target.value, 10) : undefined)} style={inputStyle} placeholder="Min ELO" aria-label="Minimum ELO" />
          <input type="number" value={form.elo_max ?? ""} onChange={e => set("elo_max", e.target.value ? parseInt(e.target.value, 10) : undefined)} style={inputStyle} placeholder="Max ELO" aria-label="Maximum ELO" />
        </div>
      </div>
      <label style={{ ...labelStyle, display: "flex", alignItems: "center", cursor: "pointer" }}>
        <input type="checkbox" checked={form.kyc_required} onChange={e => set("kyc_required", e.target.checked)} style={{ marginRight: "0.75rem", accentColor: "var(--primary)" }} />
        REQUIRE KYC / CACF CLEARANCE
      </label>
      <div>
        <label style={labelStyle}>WHO MAY ENTER</label>
        <select
          value={(form.checked_games_needed ?? 0) > 0 ? "qualified" : "open"}
          onChange={e => set("checked_games_needed", e.target.value === "qualified" ? 20 : 0)}
          style={inputStyle}
          aria-label="Who may enter"
        >
          <option value="open">Open: anyone who is not banned</option>
          <option value="qualified">Qualified: players with enough checked games</option>
        </select>
        {(form.checked_games_needed ?? 0) > 0 && (
          <input type="number" min={1} value={form.checked_games_needed}
            onChange={e => set("checked_games_needed", Math.max(1, parseInt(e.target.value, 10) || 1))}
            style={{ ...inputStyle, marginTop: "0.5rem" }} aria-label="Checked games needed" />
        )}
        <Hint>Every game is checked and prizes are held either way. Open events suit the early days: keep their prizes small.</Hint>
      </div>
      <div>
        <label style={labelStyle}>JOIN PASSWORD (OPTIONAL — MAKES IT PRIVATE)</label>
        <input type="text" value={form.password ?? ""} onChange={e => set("password", e.target.value || undefined)} placeholder="Leave blank for a public tournament" style={inputStyle} aria-label="Join password" />
        <Hint>Stored only as an argon2 hash.</Hint>
      </div>
      <div>
        <label style={labelStyle}>SCHEDULED START (OPTIONAL)</label>
        <input type="datetime-local" aria-label="Scheduled start"
          value={form.scheduled_at ? toLocalInput(form.scheduled_at) : ""}
          onChange={e => set("scheduled_at", e.target.value ? Math.floor(new Date(e.target.value).getTime() / 1000) : undefined)}
          style={inputStyle} />
        <Hint>{form.scheduled_at
          ? "Starts at this time if enough players have joined; otherwise it is cancelled and refunded after a grace period."
          : "No schedule: registration opens immediately and it starts as described in Basics."}</Hint>
      </div>
    </>,

    // Review
    <>
      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "8px" }}>
        <Metric label="NAME" value={name} />
        <Metric label="FORMAT" value={form.format === "Swiss" ? `Swiss · ${form.swiss_rounds} rounds` : "Single elimination"} />
        <Metric label="PLAYERS" value={form.format === "Swiss" ? `${form.min_players ?? Math.min(form.max_players, 8)}–${form.max_players}` : `${form.max_players} (starts when full)`} />
        <Metric label="ENTRY FEE" value={paid ? fmtUsdc(entryUnits ?? 0) : "Free"} />
        <Metric label="PRIZE" value={hasPrize ? `${fmtUsdc(parseUsdc(form.usdc_prize ?? "") ?? 0)} · sponsor ${shortAddress(form.usdc_sponsor ?? "")}` : "None"} />
        <Metric label="START" value={form.scheduled_at ? new Date(form.scheduled_at * 1000).toLocaleString() : "When ready"} />
      </div>
      {preflightLoading && <div style={{ color: "var(--text-dim)" }}>Checking costs…</div>}
      {!preflightLoading && preflight?.cost && preflight?.wallet && (
        <div style={{ padding: "1rem", border: `1px solid ${affordable ? "#4ade80" : "#f87171"}`, borderRadius: "12px", background: affordable ? "rgba(74,222,128,0.08)" : "rgba(248,113,113,0.08)" }}>
          <strong style={{ color: affordable ? "#4ade80" : "#f87171" }}>{affordable ? "SERVER WALLET COVERS THE NETWORK COSTS" : "SERVER WALLET IS TOO LOW"}</strong>
          <div style={{ marginTop: "6px", fontSize: "12px", color: "var(--text-dim)" }}>
            Needs {sol(workingCapital)} for network costs; balance {sol(preflight.wallet.balance_lamports)}.
          </div>
          <Hint>Cost estimate assumes 40 moves per game (confidence: {String(preflight.cost.er_cost_confidence)}).</Hint>
        </div>
      )}
    </>,
  ];

  const last = step === STEPS.length - 1;
  return (
    <div style={{ backgroundColor: "var(--surface)", borderRadius: "12px", padding: "2.5rem", border: "1px solid var(--border)", width: "100%", maxWidth: "800px", margin: "0 auto" }}>
      <div style={{ display: "flex", gap: "8px", marginBottom: "2rem" }}>
        {STEPS.map((label, i) => (
          <button key={label} type="button" disabled={i > step} onClick={() => setStep(i)}
            style={{ flex: 1, background: "none", border: "none", borderTop: `4px solid ${i <= step ? "var(--primary)" : "rgba(255,255,255,0.08)"}`, color: i === step ? "#fff" : "var(--text-dim)", fontSize: "11px", fontWeight: 800, letterSpacing: "1px", paddingTop: "8px", cursor: i < step ? "pointer" : "default" }}>
            {i + 1}. {label.toUpperCase()}
          </button>
        ))}
      </div>

      <h2 style={{ color: "#fff", fontSize: "24px", fontWeight: 800, marginTop: 0 }}>{initialConfig ? "Duplicate tournament" : "New tournament"} · {STEPS[step]}</h2>
      <div style={{ display: "flex", flexDirection: "column", gap: "1.5rem" }}>{steps[step]}</div>

      {(error || (blocker && step === STEPS.length - 1 && !preflightLoading)) && (
        <div role="alert" style={{ marginTop: "1.5rem", padding: "1rem", backgroundColor: "rgba(239, 68, 68, 0.1)", border: "1px solid #ef4444", borderRadius: "12px", color: "#ef4444", fontSize: "13px" }}>
          {error || blocker}
        </div>
      )}
      {blocker && step < STEPS.length - 1 && <Hint>{blocker}</Hint>}

      <div style={{ display: "flex", justifyContent: "space-between", marginTop: "2.5rem", paddingTop: "1.5rem", borderTop: "1px solid var(--border)" }}>
        <button type="button" onClick={() => (step === 0 ? onCancel() : setStep(step - 1))} disabled={submitting}
          style={{ padding: "0.85rem 2rem", borderRadius: "8px", backgroundColor: "transparent", color: "var(--text-dim)", border: "1px solid var(--border)" }}>
          {step === 0 ? "CANCEL" : "BACK"}
        </button>
        <button type="button" className="primary" disabled={Boolean(blocker) || submitting}
          onClick={() => (last ? void submit() : setStep(step + 1))}
          style={{ padding: "0.85rem 2.5rem", borderRadius: "8px", opacity: blocker || submitting ? 0.5 : 1 }}>
          {last ? (submitting ? "CREATING ON-CHAIN…" : "CREATE TOURNAMENT") : "CONTINUE"}
        </button>
      </div>
    </div>
  );
}

/** The server wallet pays network costs in SOL. */
const sol = (lamports: number) => `${(lamports / 1e9).toFixed(4)} SOL`;
const toLocalInput = (unix: number) => {
  const d = new Date(unix * 1000);
  return new Date(d.getTime() - d.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
};

const Hint = ({ children }: { children: React.ReactNode }) => (
  <div style={{ fontSize: "11px", color: "var(--text-dim)", marginTop: "6px" }}>{children}</div>
);

const Metric = ({ label, value }: { label: string; value: string }) => (
  <div style={{ padding: "12px", background: "rgba(255,255,255,0.04)", border: "1px solid var(--border)", borderRadius: "8px" }}>
    <div style={{ color: "var(--text-dim)", fontSize: "10px", fontWeight: 800 }}>{label}</div>
    <div style={{ color: "#fff", fontSize: "14px", fontWeight: 800, marginTop: "4px" }}>{value}</div>
  </div>
);

const shortAddress = (address: string): string => {
  const trimmed = address.trim();
  return trimmed.length > 10 ? `${trimmed.slice(0, 4)}…${trimmed.slice(-4)}` : trimmed;
};

/** Wire prize shares use basis points (10000 = 100%); the UI edits percentages. */
const bpsToPercentInput = (bps: number): string => (bps === 0 ? "0" : String(bps / 100));
const percentInputToBps = (raw: string): number => {
  const pct = parseFloat(raw);
  return Number.isFinite(pct) && pct >= 0 ? Math.round(pct * 100) : 0;
};
const prizeShareTotalBps = (shares?: number[]): number => (shares || []).reduce((sum, v) => sum + (v || 0), 0);

const choiceStyle = (active: boolean): React.CSSProperties => ({
  flex: 1, padding: "0.9rem", borderRadius: "12px", fontSize: "12px", fontWeight: 800, cursor: "pointer",
  border: `1px solid ${active ? "var(--primary)" : "var(--border)"}`,
  background: active ? "rgba(255,255,255,0.15)" : "rgba(0,0,0,0.2)",
  color: active ? "var(--primary)" : "var(--text-dim)",
});

const labelStyle: React.CSSProperties = { display: "block", color: "var(--text-dim)", fontSize: "11px", fontWeight: 800, letterSpacing: "1.5px", marginBottom: "10px" };
const inputStyle: React.CSSProperties = { width: "100%", padding: "1rem 1.25rem", backgroundColor: "rgba(0, 0, 0, 0.2)", border: "1px solid var(--border)", borderRadius: "16px", color: "#ffffff", fontSize: "14px", outline: "none" };

