import type { TournamentDetail } from "./tournamentDetail";

/** What the operator can do next. Each maps to one button in the lifecycle panel. */
export type LifecycleAction = "start" | "approve-release";

export interface NextStep {
  tone: "action" | "waiting" | "done" | "problem";
  title: string;
  detail: string;
  action?: LifecycleAction;
}

/** Swiss may start at its minimum; the program only starts a bracket when full. */
export function playersNeededToStart(t: TournamentDetail): number {
  if (t.format === "SingleElimination") return t.max_players;
  return Math.max(2, t.min_players ?? Math.min(t.max_players, 8));
}

/**
 * The single next thing to do for `t`, in lifecycle order: the sponsor funds
 * the prize, gather players, start, play (automatic), then pay out.
 */
export function nextStep(t: TournamentDetail): NextStep {
  const status = t.status.toLowerCase();
  const registered = t.players.length;

  if (status === "cancelled") {
    return { tone: "done", title: "Cancelled", detail: "Entry fees went back to the players and the prize to its sponsor." };
  }

  if (status === "completed") {
    if (t.prizes_distributed) {
      return { tone: "done", title: "Finished — prizes paid", detail: "Winners have been paid on-chain." };
    }
    const held = Boolean(t.results_under_review);
    return {
      tone: held ? "action" : "waiting",
      title: held ? "Finished — results under review" : "Finished — payout pending",
      detail: "Prizes are paid once every game is checked and clean. Anything else waits for you under Held prizes. Large events (500 USDC and up) also wait 48 hours and need your approval.",
      action: held && !t.prize_release_approved ? "approve-release" : undefined,
    };
  }

  if (status === "active") {
    const round = t.format === "Swiss" && t.current_round
      ? ` Round ${t.current_round} of ${t.total_rounds ?? "?"}.`
      : "";
    return {
      tone: "waiting",
      title: "In progress",
      detail: `Games are created, played and settled automatically.${round} Use the Matches tab only for emergency overrides.`,
    };
  }

  // Registration.
  if (t.usdc_prize && !t.usdc_prize.funded) {
    return {
      tone: "waiting",
      title: `Waiting for the sponsor — ${t.usdc_prize.amount} USDC`,
      detail: "Nobody can register until the sponsor funds the prize. Send them the sponsor link from the prize card below.",
    };
  }

  const needed = playersNeededToStart(t);
  if (registered < needed) {
    const how = t.format === "SingleElimination"
      ? "A bracket starts automatically the moment it is full."
      : `Swiss can start once ${needed} players have joined.`;
    return {
      tone: "waiting",
      title: `Waiting for players — ${registered}/${needed}`,
      detail: `${how} Share the Blink to fill it.`,
    };
  }

  return {
    tone: "action",
    title: t.format === "SingleElimination" ? "Bracket full — ready to start" : `Ready to start — ${registered} players`,
    detail: t.format === "SingleElimination"
      ? "It starts on its own; start now if it has not after a minute (this also retries a failed on-chain start)."
      : `Pairs round 1 of ${t.total_rounds ?? "?"} and starts the tournament on-chain.`,
    action: "start",
  };
}
