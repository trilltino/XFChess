import type { PlayerReport } from "./api";

/** A player report in one line: who, which game, how many players reported the same wallet. */
export function describeReport(r: PlayerReport, now = Date.now() / 1000): string {
  const short = (w: string) => `${w.slice(0, 6)}…`;
  const hours = Math.max(0, Math.floor((now - r.created_at) / 3600));
  const age = hours < 1 ? "under an hour ago" : hours < 48 ? `${hours} h ago` : `${Math.floor(hours / 24)} days ago`;
  const others = r.reporters_total > 1 ? ` · reported by ${r.reporters_total} players` : "";
  return `${short(r.reported)} reported by ${short(r.reporter)} in game ${r.game_id}, ${age}${others}`;
}
