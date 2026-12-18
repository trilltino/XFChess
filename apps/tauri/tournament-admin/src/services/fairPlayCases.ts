import type { FairPlayCase } from "./api";

const KINDS: Record<string, string> = {
  linked_players: "Linked wallets",
  one_sided: "One side keeps winning",
  repeated_game: "The same game again",
  short_wins: "Quick wins",
  quick_draws: "Quick draws",
  rating_drop: "Rating fell before a rated event",
};

/** The case's kind in words; an unknown kind is shown as it is. */
export function caseKind(kind: string): string {
  return KINDS[kind] ?? kind;
}

/** Where the case is, who it is about and how old it is, in one line. */
export function describeCase(c: FairPlayCase, now = Date.now() / 1000): string {
  const short = (w: string) => `${w.slice(0, 6)}…`;
  const where = c.game_id ? `game ${c.game_id}` : c.tournament_id !== null ? `event ${c.tournament_id}` : "no game";
  const event = c.game_id && c.tournament_id !== null ? ` (event ${c.tournament_id})` : "";
  const hours = Math.max(0, Math.floor((now - c.opened_at) / 3600));
  const age = hours < 1 ? "under an hour ago" : hours < 48 ? `${hours} h ago` : `${Math.floor(hours / 24)} days ago`;
  return `${caseKind(c.kind)}: ${where}${event} · ${c.wallets.map(short).join(" and ")} · opened ${age}`;
}

/** What closing the case did, for a closed case. */
export function describeDecision(c: FairPlayCase): string | null {
  if (c.status !== "closed" || !c.decision) return null;
  const words = c.decision === "no_action" ? "No action" : c.decision === "confirmed" ? "Confirmed" : c.decision.replace(/_/g, " ");
  return c.decision_note ? `${words}: ${c.decision_note}` : words;
}
