export interface RawTournamentDetail {
  [key: string]: any;
}

export interface TournamentDetail {
  tournament_id: number;
  name: string;
  status: string;
  max_players: number;
  /** USDC units; 0 is a free event, and an event from before USDC. */
  entry_fee_units: number;
  players: string[];
  player_elos?: number[];
  usdc_prize_units?: number;
  prize_shares: [number, number, number, number, number, number, number, number, number, number];
  winner?: string;
  second_place?: string;
  third_place?: string;
  fourth_place?: string;
  kyc_required?: boolean;
  scheduled_at?: number;
  elo_min?: number;
  elo_max?: number;
  format: "SingleElimination" | "Swiss";
  current_round?: number;
  total_rounds?: number;
  round_deadline_at?: number | null;
  min_players?: number | null;
  prizes_distributed?: boolean;
  prize_release_approved?: boolean;
  /** Finished, with prizes held by the fair play checks. */
  results_under_review?: boolean;
  /** "Who may enter": checked games a wallet needs. 0 is an open event. */
  checked_games_needed?: number;
  /** A join password exists; the hash itself is never served. */
  is_private?: boolean;
  /** A sponsored USDC prize and whether its sponsor has funded it yet. */
  usdc_prize?: {
    mint: string;
    sponsor: string | null;
    amount: string;
    funded: boolean;
    funded_amount: string;
    fund_action: string;
  } | null;
  swiss_data?: {
    current_round: number;
    total_rounds: number;
    standings: {
      player_id: string;
      score: number;
      buchholz: number;
      sonneborn: number;
      rating: number;
      rank: number;
    }[];
    withdrawn_players?: string[];
    absent_players?: string[];
    forbidden_pairs?: [string, string][];
    manual_pairings_next_round?: { white: string; black: string }[];
    round_deadline_at?: number | null;
    rounds: {
      round: number;
      pairings: { white: string; black: string; board: number }[];
      byes: string[];
    }[];
  } | null;
}

export function normalizeTournamentDetail(raw: RawTournamentDetail): TournamentDetail {
  const rawFormat = raw.format;
  const format = typeof rawFormat === "string"
    ? rawFormat.toLowerCase().includes("swiss") ? "Swiss" : "SingleElimination"
    : rawFormat && typeof rawFormat === "object" && "Swiss" in rawFormat
      ? "Swiss"
      : "SingleElimination";
  const swissData = raw.swiss_data ?? null;

  return {
    ...raw,
    format,
    entry_fee_units: raw.currency === "USDC" ? raw.entry_fee ?? 0 : 0,
    swiss_data: swissData,
    current_round: raw.current_round ?? swissData?.current_round,
    total_rounds: raw.total_rounds ?? swissData?.total_rounds,
    // The store keeps the Swiss round deadline inside swiss_data.
    round_deadline_at: raw.round_deadline_at ?? swissData?.round_deadline_at ?? null,
  } as TournamentDetail;
}
