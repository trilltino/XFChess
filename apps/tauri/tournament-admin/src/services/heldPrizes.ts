import type { GameCheck, HeldPrizeEvent, HeldWager, HoldReason } from "./api";

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** One hold reason in plain words, for the Held prizes list. */
export function describeReason(r: HoldReason, now = Date.now() / 1000): string {
  switch (r.reason) {
    case "unchecked":
      return `${plural(r.games.length, "game has", "games have")} no result yet`;
    case "not_checked":
      return `${plural(r.games.length, "game", "games")} could not be checked (analysis failed)`;
    case "review":
      return `${plural(r.games.length, "game was", "games were")} sent to review`;
    case "flagged":
      return `${plural(r.games.length, "game was", "games were")} flagged (${plural(r.wallets.length, "player", "players")})`;
    case "ended_early":
      return `${plural(r.games.length, "game", "games")} ended in under 10 half-moves`;
    case "report_window": {
      const hours = Math.max(0, Math.ceil((r.until - now) / 3600));
      return `Large event: player reports are open for ${plural(hours, "more hour", "more hours")}`;
    }
    case "needs_approval":
      return "Large event: needs your approval";
    case "kept_by_admin":
      return "You chose to keep holding";
    case "lookup_failed":
      return `The checks could not be read: ${r.error}`;
  }
}

/** A game's result in a few words. */
export function describeCheck(c: GameCheck): string {
  switch (c.result) {
    case "pending": return "no result yet";
    case "clean": return "clean";
    case "too_short": return c.plies === 0 ? "no moves (no-show)" : `ended after ${c.plies} half-moves`;
    case "not_checked": return `not checked: ${c.reason}`;
    case "review": return "review";
    case "flag": return `flagged: ${c.wallets.join(", ")}`;
  }
}

/** Whether "Approve and pay" can be pressed now. A large event must finish its report window first. */
export function canApprove(e: HeldPrizeEvent, now = Date.now() / 1000): boolean {
  if (e.approved) return false;
  return !e.large || (e.report_window_ends_at !== null && now >= e.report_window_ends_at);
}

/** Games worth opening first: anything not clean and not a no-show. */
export function gamesToLookAt(e: HeldPrizeEvent) {
  return e.games.filter(g => g.check.result !== "clean" && !(g.check.result === "too_short" && g.check.plies === 0));
}

/** Players the analysis flagged in this event, each once. A person decides whether to remove them. */
export function flaggedWallets(e: HeldPrizeEvent): string[] {
  const wallets = e.reasons.flatMap(r => (r.reason === "flagged" ? r.wallets : []));
  return [...new Set(wallets)];
}

/** A held wager in a few words. */
export function describeWager(w: HeldWager): string {
  const sol = (w.wager_lamports / 1e9).toLocaleString(undefined, { maximumFractionDigits: 4 });
  const result = w.winner === null ? "drawn" : w.winner === w.white ? "won by white" : "won by black";
  return `${sol} SOL each, ${result}, ${w.reason === "flagged" ? "flagged" : "sent to review"}`;
}
