
// Use Rust-routed fetch for the loopback webview to avoid browser CORS.
// Access is scoped by capabilities/admin-http.json.
import { fetch } from "@tauri-apps/plugin-http";
import type { SwissResultRequest, CancellationResponse, TournamentOperation } from "./adminFlows";
import { normalizeTournamentDetail, type TournamentDetail } from "./tournamentDetail";
import type { HostResources } from "./operations";

/** The header that carries the admin session (see services/adminLogin.ts). */
export const SESSION_HEADER = "X-Admin-Session";

export type { TournamentDetail };

export interface ApiError {
  message: string;
  status?: number;
  code?: string;
}

export interface ApiResponse<T = any> {
  data?: T;
  error?: ApiError;
  ok: boolean;
}

function invalidMoney(value: unknown): boolean {
  if (!value || typeof value !== "object") return false;
  return Object.entries(value).some(([key, amount]) =>
    (key === "lamports" || key.endsWith("_lamports"))
      ? typeof amount !== "number" || !Number.isSafeInteger(amount) || amount < 0
      : invalidMoney(amount));
}

/**
 * The sponsor page lives on the website, which shares the backend's origin in
 * production; a local backend on :8090 pairs with the Vite site on :5173.
 */
export function sponsorPageUrl(backendUrl: string, tournamentId: number): string {
  let origin = "https://xfchess.com";
  try {
    const url = new URL(backendUrl);
    origin = url.port === "8090" ? `${url.protocol}//${url.hostname}:5173` : url.origin;
  } catch {
    // Keep the production site for an unparsable URL.
  }
  return `${origin}/sponsor/${tournamentId}`;
}

/**
 * A dial.to link that renders one of a tournament's Solana Actions as a Blink, e.g.
 * `blinkUrl(base, 7)` for the Join card or `blinkUrl(base, 7, "fund-prize")`.
 * Blink clients only load actions over HTTPS, so a local backend's link will not render.
 */
export function blinkUrl(backendUrl: string, tournamentId: number, action = ""): string {
  let origin = "https://xfchess.com";
  try {
    origin = new URL(backendUrl).origin.replace(/^http:/, "https:");
  } catch {
    // Keep the production site for an unparsable URL.
  }
  const path = action ? `/${action}` : "";
  const actionUrl = `${origin}/api/actions/tournament/${tournamentId}${path}`;
  return `https://dial.to/?action=${encodeURIComponent(`solana-action:${actionUrl}`)}`;
}

class ApiClient {
  private baseUrl: string;
  private token: string | null = null;
  private generation = 0;

  // The admin session is held in memory here; useAuth persists it in the OS
  // credential store (services/credentials.ts).
  constructor(baseUrl: string = "http://127.0.0.1:8090") {
    this.baseUrl = baseUrl;
  }

  setCredentials(token: string, baseUrl: string) {
    this.generation++;
    this.token = token;
    this.baseUrl = baseUrl;
  }

  clearCredentials() {
    this.generation++;
    this.token = null;
  }

  /** The website page where a tournament's sponsor funds its USDC prize. */
  sponsorPageUrl(tournamentId: number): string {
    return sponsorPageUrl(this.baseUrl, tournamentId);
  }

  /** A shareable Blink for one of a tournament's Solana Actions. */
  blinkUrl(tournamentId: number, action = ""): string {
    return blinkUrl(this.baseUrl, tournamentId, action);
  }

  private async request<T>(
    endpoint: string,
    options: RequestInit = {}
  ): Promise<ApiResponse<T>> {
    if (typeof options.body === "string") {
      try {
        if (invalidMoney(JSON.parse(options.body))) return { ok: false, error: { message: "Amounts must be finite whole lamports within the supported range.", code: "INVALID_AMOUNT" } };
      } catch {
        return { ok: false, error: { message: "Invalid JSON request body.", code: "INVALID_BODY" } };
      }
    }
    const url = `${this.baseUrl}${endpoint}`;
    const generation = this.generation;
    const controller = new AbortController();
    const abort = () => controller.abort();
    options.signal?.addEventListener("abort", abort, { once: true });
    if (options.signal?.aborted) controller.abort();
    const deadline = setTimeout(abort, 30_000);

    const headers = new Headers({
      "Content-Type": "application/json",
    });

    if (options.headers) {
      Object.entries(options.headers).forEach(([key, value]) => {
        headers.set(key, value as string);
      });
    }

    if (this.token) {
      headers.set(SESSION_HEADER, this.token);
    }

    try {
      console.log(` Fetching: ${endpoint}...`);
      const response = await fetch(url, {
        ...options,
        headers,
        signal: controller.signal,
      });

      let data: any;
      const contentType = response.headers.get("content-type");

      if (contentType && contentType.includes("application/json")) {
        data = await response.json();
      } else {
        data = await response.text();
      }

      if (generation !== this.generation) {
        return { ok: false, error: { message: "Connection changed during request", code: "STALE_RESPONSE" } };
      }
      if (response.ok) {
        console.log(` Success: ${endpoint} (HTTP ${response.status})`);
        return {
          data,
          ok: true,
        };
      } else {
        const errorMsg = data?.message || data || `HTTP ${response.status}`;
        console.error(` Failed: ${endpoint} - ${errorMsg}`);
        return {
          error: {
            message: errorMsg,
            status: response.status,
            code: data?.code,
          },
          ok: false,
        };
      }
    } catch (error) {
      const errorMsg = error instanceof Error ? error.message : "Network error";
      console.error(` Network Error: ${endpoint} - ${errorMsg}`);
      return {
        error: {
          message: errorMsg,
          code: "NETWORK_ERROR",
        },
        ok: false,
      };
    } finally {
      clearTimeout(deadline);
      options.signal?.removeEventListener("abort", abort);
    }
  }

  // Tournament endpoints
  async getTournamentOperations(id: number) {
    return this.request<{ operations: TournamentOperation[] }>(`/admin/tournament/${id}/operations`);
  }
  async recordSwissResult(id: number, result: SwissResultRequest) {
    return this.request<{ ok: boolean }>(`/admin/tournament/${id}/result`, { method: "POST", body: JSON.stringify(result) });
  }

  /** "Approve and pay": the event is paid as played. `note` goes to the audit log. */
  async approvePrizeRelease(id: number, note = "") {
    return this.request<{ ok: boolean }>(`/admin/tournament/${id}/approve-prize-release`, { method: "POST", body: JSON.stringify({ note }) });
  }

  /** "Keep holding": the prizes stay held, even once every game is clean, until approved. */
  async keepPrizeHold(id: number, note = "") {
    return this.request<{ ok: boolean }>(`/admin/tournament/${id}/keep-holding`, { method: "POST", body: JSON.stringify({ note }) });
  }

  /** Finished events whose prizes are held, with what holds each one. */
  async getHeldPrizeEvents() {
    return this.request<{ events: HeldPrizeEvent[] }>("/admin/tournament/held");
  }

  /** Removes a player from an event's prizes for fair play reasons; the next players move up. */
  async removeFromPrizes(id: number, wallet: string, note: string, adminToken: string) {
    return this.request<{ ok: boolean; signature: string }>(`/admin/tournament/${id}/remove-from-prizes`, {
      method: "POST",
      body: JSON.stringify({ wallet, note, admin_token: adminToken }),
    });
  }

  /** Reports players filed against their opponents, newest first. */
  async getPlayerReports() {
    return this.request<{ reports: PlayerReport[] }>("/admin/anti-cheat/player-reports");
  }

  /** Fair play cases, newest first. */
  async getFairPlayCases(openOnly: boolean) {
    return this.request<{ cases: FairPlayCase[] }>(`/admin/anti-cheat/cases${openOnly ? "?open=true" : ""}`);
  }

  /** Closes a case with a decision; it releases the case's hold. Needs the admin token. */
  async closeFairPlayCase(id: number, decision: CaseDecision, note: string, adminToken: string) {
    return this.request<{ ok: boolean }>(`/admin/anti-cheat/cases/${id}/close`, {
      method: "POST",
      body: JSON.stringify({ decision, note, admin_token: adminToken }),
    });
  }

  /** Everything about a game or event under review, for the case screen. */
  async getCaseFile(subject: string) {
    return this.request<CaseFile>(`/admin/anti-cheat/case-file?subject=${encodeURIComponent(subject)}`);
  }

  /** A message to a player about one of their reviews; they read it in the game. */
  async messagePlayer(subject: string, wallet: string, body: string) {
    return this.request<{ ok: boolean }>("/admin/anti-cheat/messages", {
      method: "POST",
      body: JSON.stringify({ subject, wallet, body }),
    });
  }

  /** Appeals, oldest first. */
  async getAppeals(openOnly: boolean) {
    return this.request<{ appeals: FairPlayAppeal[] }>(`/admin/anti-cheat/appeals${openOnly ? "?open=true" : ""}`);
  }

  /** Decides an appeal; the player is told. */
  async decideAppeal(id: number, decision: AppealDecision, note: string) {
    return this.request<{ ok: boolean }>(`/admin/anti-cheat/appeals/${id}/decide`, {
      method: "POST",
      body: JSON.stringify({ decision, note }),
    });
  }

  /** Wagers held on chain for a fair play decision. */
  async getHeldWagers() {
    return this.request<{ wagers: HeldWager[] }>("/admin/dispute/wagers/held");
  }

  /** Decides a held wager: as played, to one player, or a draw. `note` stays off chain. */
  async decideWager(gameId: string, decision: WagerDecision, note: string, adminToken: string) {
    return this.request<{ ok: boolean; signature: string }>(`/admin/dispute/wagers/${gameId}/decide`, {
      method: "POST",
      body: JSON.stringify({ decision, note, admin_token: adminToken }),
    });
  }

  async getTournaments() {
    const response = await this.request<any>("/api/tournaments");
    if (!response.ok) return response as ApiResponse<TournamentSummary[]>;
    return {
      ...response,
      data: normalizeTournamentList(response.data),
    };
  }

  async getTournament(id: number): Promise<ApiResponse<TournamentDetail>> {
    const response = await this.request<Record<string, any>>(`/api/tournament/${id}`);
    if (!response.ok || !response.data) return response as ApiResponse<TournamentDetail>;
    return { ...response, data: normalizeTournamentDetail(response.data) };
  }

  // Swiss roster management. Withdrawal forfeits the player's open board and drops
  // them from later pairings; marking absent forfeits one round only.
  async withdrawSwissPlayer(tournamentId: number, playerId: string) {
    return this.request<unknown>(`/admin/tournament/${tournamentId}/withdraw`, {
      method: "POST",
      body: JSON.stringify({ player_id: playerId }),
    });
  }

  async markSwissAbsent(tournamentId: number, playerId: string, round: number) {
    return this.request<unknown>(`/admin/tournament/${tournamentId}/absent`, {
      method: "POST",
      body: JSON.stringify({ player_id: playerId, round }),
    });
  }

  async rejoinSwissPlayer(tournamentId: number, playerId: string) {
    return this.request<unknown>(`/admin/tournament/${tournamentId}/rejoin`, {
      method: "POST",
      body: JSON.stringify({ player_id: playerId }),
    });
  }

  /** Never pair these two (e.g. same club/family); applies from the next round. */
  async addForbiddenPair(tournamentId: number, playerA: string, playerB: string) {
    return this.request<unknown>(`/admin/tournament/${tournamentId}/forbidden-pair`, {
      method: "POST",
      body: JSON.stringify({ player_a: playerA, player_b: playerB }),
    });
  }

  async removeForbiddenPair(tournamentId: number, playerA: string, playerB: string) {
    return this.request<unknown>(`/admin/tournament/${tournamentId}/forbidden-pair`, {
      method: "DELETE",
      body: JSON.stringify({ player_a: playerA, player_b: playerB }),
    });
  }

  /** Forces one board of the next round's pairings. */
  async addManualPairing(tournamentId: number, white: string, black: string) {
    return this.request<unknown>(`/admin/tournament/${tournamentId}/manual-pair`, {
      method: "POST",
      body: JSON.stringify({ white, black }),
    });
  }

  async removeManualPairing(tournamentId: number, white: string, black: string) {
    return this.request<unknown>(`/admin/tournament/${tournamentId}/manual-pair`, {
      method: "DELETE",
      body: JSON.stringify({ white, black }),
    });
  }

  /**
   * Starts now: Swiss pairs round 1; a single-elimination bracket must be full (the
   * backend explains otherwise). Also retries an on-chain start that failed.
   */
  async startTournament(tournamentId: number) {
    return this.request<{ ok: boolean; queued?: boolean; rounds?: number; players?: number }>(
      `/admin/tournament/${tournamentId}/start`,
      { method: "POST", body: JSON.stringify({}) },
    );
  }

  async createTournament(data: CreateTournamentRequest) {
    return this.request<{ tournament_id: number; [key: string]: unknown }>("/admin/tournament/create", {
      method: "POST",
      body: JSON.stringify(data),
    });
  }

  async predictTournamentCost(data: {
    max_players: number;
    format: string;
    average_moves?: number;
  }) {
    return this.request<any>("/admin/tournament/predict-cost", {
      method: "POST",
      body: JSON.stringify(data),
    });
  }

  async getOperatorAffordability() {
    return this.request<any>("/admin/operator-affordability");
  }

  async getTournamentBracket(id: number) {
    return this.request<any>(`/api/tournament/${id}/bracket`);
  }

  async recordResult(tournamentId: number, matchIndex: number, winner: string, loser: string, reason?: string) {
    return this.request<any>(`/admin/tournament/${tournamentId}/record-result`, {
      method: "POST",
      body: JSON.stringify({
        match_index: matchIndex,
        winner,
        loser,
        ...(reason ? { reason } : {}),
      }),
    });
  }

  async initializeSwiss(tournamentId: number) {
    return this.request<any>(`/admin/tournament/${tournamentId}/initialize-swiss`, {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  async advanceRound(tournamentId: number) {
    return this.request<any>(`/admin/tournament/${tournamentId}/advance-round`, { method: "POST", body: JSON.stringify({}) });
  }

  async reseedPlayers(tournamentId: number, players: string[]) {
    return this.request<any>(`/admin/tournament/${tournamentId}/reseed`, { method: "POST", body: JSON.stringify({ players }) });
  }

  async getEscrowBalance(tournamentId: number) {
    return this.request<any>(`/admin/tournament/${tournamentId}/escrow-balance`);
  }

  async getRegistrationReconciliation(tournamentId: number) {
    return this.request<any>(`/admin/tournament/${tournamentId}/registration-reconciliation`);
  }

  async getTournamentTransactions(tournamentId: number) {
    return this.request<any>(`/admin/tournament/${tournamentId}/transactions`);
  }

  // Offline-event writes require admin access; published events are publicly readable.
  async listOfflineTournaments() {
    return this.request<OfflineTournamentSummary[]>("/admin/offline-tournaments");
  }

  async createOfflineTournament(data: CreateOfflineTournamentRequest) {
    return this.request<OfflineTournamentRecord>("/admin/offline-tournaments", {
      method: "POST",
      body: JSON.stringify(data),
    });
  }

  async getOfflineTournament(tournamentId: string) {
    return this.request<OfflineTournamentRecord>(
      `/admin/offline-tournaments/${encodeURIComponent(tournamentId)}`
    );
  }

  async updateOfflineTournament(tournamentId: string, data: UpdateOfflineTournamentRequest) {
    return this.request<OfflineTournamentRecord>(
      `/admin/offline-tournaments/${encodeURIComponent(tournamentId)}`,
      {
        method: "POST",
        body: JSON.stringify(data),
      }
    );
  }

  // Tournament templates — backend-persisted (SQLite), shared across
  // machines and audit-logged. Replaces the old localStorage-only store.
  async listTemplates() {
    return this.request<{ templates: { name: string; data: any; created_at: number; updated_at: number }[] }>(
      "/admin/tournament-templates"
    );
  }

  async saveTemplate(name: string, data: any) {
    return this.request<{ ok: boolean; name: string }>("/admin/tournament-templates", {
      method: "POST",
      body: JSON.stringify({ name, data }),
    });
  }

  async deleteTemplate(name: string) {
    return this.request<{ ok: boolean; name: string }>(`/admin/tournament-templates/${encodeURIComponent(name)}`, {
      method: "DELETE",
    });
  }

  async setRoundDeadline(tournamentId: number, deadlineAt: number | null) {
    return this.request<any>(`/admin/tournament/${tournamentId}/set-round-deadline`, {
      method: "POST",
      body: JSON.stringify({ deadline_at: deadlineAt }),
    });
  }

  // Fund guaranteed prizes after creation and before registration;
  // paid tournaments reject registration until this runs.
  async fundTournamentPrize(tournamentId: number, amountLamports: number) {
    return this.request<{ ok: boolean; tournament_id: number; amount_lamports: number; signature: string }>(
      `/admin/tournament/${tournamentId}/fund-prize`,
      { method: "POST", body: JSON.stringify({ amount_lamports: amountLamports }) }
    );
  }

  // Cancels the tournament on-chain (refunds entry fees + returns the
  // guaranteed prize to the operator) and marks it Cancelled in the store.
  async cancelTournament(tournamentId: number) {
    return this.request<CancellationResponse>(
      `/admin/tournament/${tournamentId}/cancel`,
      { method: "POST", body: JSON.stringify({}) }
    );
  }

  // Delete only terminal tournaments from the local list, without changing chain state.
  async deleteTournament(tournamentId: number) {
    return this.request<{ ok: boolean; tournament_id: number }>(
      `/admin/tournament/${tournamentId}`,
      { method: "DELETE" }
    );
  }

  // Player management
  async getPlayerHistory(wallet: string) {
    return this.request<any>(`/admin/players/${wallet}/history`);
  }

  async banPlayer(wallet: string, reason: string, durationDays?: number) {
    return this.request<any>(`/admin/players/${wallet}/ban`, { method: "POST", body: JSON.stringify({ reason, duration_days: durationDays ?? null }) });
  }

  async eloOverride(wallet: string, newElo: number, reason: string) {
    return this.request<any>(`/admin/players/${wallet}/elo-override`, { method: "POST", body: JSON.stringify({ new_elo: newElo, reason }) });
  }

  // Game admin
  async forceResign(gameId: number, winner: string) {
    return this.request<any>(`/admin/games/${gameId}/force-resign`, { method: "POST", body: JSON.stringify({ winner }) });
  }

  async flagGame(gameId: number, reason: string) {
    return this.request<any>(`/admin/games/${gameId}/flag`, { method: "POST", body: JSON.stringify({ reason }) });
  }

  // Return aggregate Stockfish verdicts; analysed=false means the worker has not processed this game.
  async getGameEval(gameId: number) {
    return this.request<{
      game_id: number; analysed: boolean; analysed_at?: number;
      white?: { pubkey: string; verdict: string; score: number; signals: Record<string, number> };
      black?: { pubkey: string; verdict: string; score: number; signals: Record<string, number> };
    }>(`/admin/anti-cheat/game/${gameId}/eval`);
  }

  // Audit + logs
  async getAuditLog(limit = 100) {
    return this.request<any>(`/admin/audit-log?limit=${limit}`);
  }

  async getTournamentAuditLog(tournamentId: number, limit = 100) {
    return this.request<any>(`/admin/audit-log?limit=${limit}&tournament_id=${tournamentId}`);
  }

  async getLogsStream() {
    return this.request<any>("/admin/logs/stream");
  }

  async debugTransaction(signature: string) {
    return this.request<any>(`/admin/debug/tx/${encodeURIComponent(signature)}`);
  }

  async getDebugCapabilities() {
    return this.request<any>("/admin/debug/capabilities");
  }

  async searchDebugGames(query: string, limit = 25) {
    return this.request<any>(
      `/admin/debug/games?query=${encodeURIComponent(query)}&limit=${limit}`
    );
  }

  async getGameDebugBundle(gameId: string | number) {
    return this.request<any>(`/admin/debug/games/${encodeURIComponent(String(gameId))}`);
  }

  async getGameDebugTransactions(gameId: string | number) {
    return this.request<any>(
      `/admin/debug/games/${encodeURIComponent(String(gameId))}/transactions`
    );
  }

  async retryMoneyAction(id: string) {
    return this.request<any>(
      `/admin/money-actions/${encodeURIComponent(id)}/retry-reconcile`,
      { method: "POST", body: JSON.stringify({}) }
    );
  }

  async markMoneyActionReview(id: string) {
    return this.request<any>(
      `/admin/money-actions/${encodeURIComponent(id)}/mark-review`,
      { method: "POST", body: JSON.stringify({}) }
    );
  }

  async getTreasuryPayouts() { return this.request<any>("/admin/treasury/payouts"); }
  async getFeeReport(period = "week") { return this.request<any>(`/admin/treasury/fee-report?period=${period}`); }
  async manualRefund(wallet: string, lamports: number, reason: string, adminToken: string) {
    return this.request<any>("/admin/treasury/refund", { method: "POST", body: JSON.stringify({ wallet, lamports, reason, admin_token: adminToken }) });
  }

  // Infrastructure
  async getHealth() { return this.request<{ status: string; git_sha: string; version: string }>("/health"); }
  /** Which Solana network and program the server runs on. */
  async getRuntimeInfo() {
    return this.request<{ environment: string; cluster: string; program_id: string; git_sha: string }>("/api/runtime-info");
  }
  async getTasksStatus() { return this.request<any>("/admin/tasks/status"); }
  async getDbStats() { return this.request<any>("/admin/db/stats"); }
  async getTlsExpiry() { return this.request<any>("/admin/tls/expiry"); }

  // Real KPI numbers (presence, confirmed txs, ER staleness/subscription,
  // fee payer balance) in one call — replaces regexing raw /metrics text.
  async getMetricsSummary() {
    return this.request<{
      online_count: number;
      resources?: HostResources | null;
      games_in_progress: number;
      transactions_confirmed_solana: number;
      er_stale_delegated_count: number;
      er_subscription_connected: boolean;
      er_last_push_age_seconds: number | null;
      feepayer_balance_lamports: number;
      // Optional worker groups keep older backend responses compatible.
      settlement?: Record<string, number | null>;
      schedulers?: Record<string, number | null>;
      anticheat?: Record<string, number | null>;
      prizes?: Record<string, number | null>;
      guards?: Record<string, number | null>;
    }>("/admin/metrics/summary");
  }

  // Moderation
  async ipBan(ip: string, reason: string) {
    return this.request<any>("/admin/moderation/ip-ban", { method: "POST", body: JSON.stringify({ ip, reason }) });
  }
  async getIpBans() { return this.request<any>("/admin/moderation/ip-bans"); }
  async assignDispute(gameId: number, reviewer: string) {
    return this.request<any>(`/admin/disputes/${gameId}/assign`, { method: "POST", body: JSON.stringify({ reviewer }) });
  }

  // Resolve disputes on chain. admin_token is a second factor distinct from the admin session.
  async resolveDispute(
    gameId: number,
    decision: "WHITE_WINS" | "BLACK_WINS" | "DRAW" | "DISMISS",
    resolutionText: string,
    whiteWallet: string,
    blackWallet: string,
    adminToken: string
  ) {
    return this.request<{ ok: boolean; tx_sig: string }>("/admin/dispute/resolve", {
      method: "POST",
      body: JSON.stringify({
        game_id: gameId,
        decision,
        resolution_text: resolutionText,
        admin_token: adminToken,
        white_wallet: whiteWallet,
        black_wallet: blackWallet,
      }),
    });
  }

  async getGameHistory(wallet: string) {
    return this.request<any>(`/games/history/${wallet}`);
  }
 
  async getGameHistoryByUsername(username: string) {
    return this.request<any>(`/games/history/username/${username}`);
  }
 
  async getGameMoves(gameId: string) {
    return this.request<any>(`/games/moves/${gameId}`);
  }

  async getGamePgn(gameId: string) {
    return this.request<{ pgn: string }>(`/games/${gameId}/pgn`);
  }
 
  async getArchiveStats() {
    return this.request<any>("/admin/archive/stats");
  }
 
  // Authenticate downloads through the session header; never place the token in a URL.
  async downloadArchive(type: "games" | "wallets"): Promise<void> {
    const res = await fetch(`${this.baseUrl}/admin/archive/download/${type}`, {
      headers: this.token ? { [SESSION_HEADER]: this.token } : {},
    });
    if (!res.ok) {
      throw new Error(`Archive download failed: HTTP ${res.status}`);
    }
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = type === "games" ? "games.xfg" : "wallets.idx";
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  }

  async getPlayers(limit: number = 50) {
    return this.request<any>(`/admin/players?limit=${limit}`);
  }
 
  async getActiveSessions() {
    return this.request<any>("/admin/active-sessions");
  }
 
  async getFeepayerBalance() {
    return this.request<any>("/admin/feepayer-balance");
  }

  async getWalletBalances() {
    return this.request<any>("/admin/wallet-balances");
  }

  async getAntiCheatReports() {
    return this.request<any>("/admin/anti-cheat/reports");
  }
 
  // Registration performs KYC verification automatically; this endpoint only reads status.
  async getKycStatus(wallet: string) {
    return this.request<{ verified: boolean; verified_at: number | null; country: string | null; requires_kyc: boolean }>(
      `/identity/status/${wallet}`
    );
  }

  // Health check
  async healthCheck() {
    return this.request<any>("/health");
  }

  async getExchangeRates() {
    return this.request<any>("/api/rates/all");
  }

  async listPuzzles(q: {
    eloMin?: number; eloMax?: number; name?: string; theme?: string;
    limit?: number; offset?: number;
  } = {}) {
    const p = new URLSearchParams();
    if (q.eloMin != null) p.set("elo_min", String(q.eloMin));
    if (q.eloMax != null) p.set("elo_max", String(q.eloMax));
    if (q.name) p.set("name", q.name);
    if (q.theme) p.set("theme", q.theme);
    if (q.limit != null) p.set("limit", String(q.limit));
    if (q.offset != null) p.set("offset", String(q.offset));
    return this.request<any>(`/admin/puzzles?${p.toString()}`);
  }

  async getPuzzle(id: string) {
    return this.request<any>(`/admin/puzzles/${id}`);
  }

  async namePuzzle(id: string, name: string) {
    return this.request<any>(`/admin/puzzles/${id}/name`, {
      method: "POST",
      body: JSON.stringify({ name }),
    });
  }

  async featurePuzzle(id: string, featured: boolean) {
    return this.request<any>(`/admin/puzzles/${id}/feature`, {
      method: "POST",
      body: JSON.stringify({ featured }),
    });
  }

  async enablePuzzle(id: string, enabled: boolean) {
    return this.request<any>(`/admin/puzzles/${id}/enable`, {
      method: "POST",
      body: JSON.stringify({ enabled }),
    });
  }

  async fundPuzzle(body: {
    scope: "puzzle" | "band" | "daily";
    puzzle_id?: string; band_lo?: number; band_hi?: number;
    reward_lamports: number; budget_lamports: number; max_per_wallet?: number;
  }) {
    return this.request<any>("/admin/puzzles/fund", {
      method: "POST",
      body: JSON.stringify(body),
    });
  }

  async getPuzzleBounties() {
    return this.request<any>("/admin/puzzles/bounties");
  }

  async closePuzzleBounty(id: number) {
    return this.request<any>(`/admin/puzzles/bounties/${id}/close`, {
      method: "POST",
      body: JSON.stringify({}),
    });
  }

  // Helper to get base URL for Blinks
  getBaseUrl() {
    return this.baseUrl;
  }
}

export const apiClient = new ApiClient();

export function normalizeTournamentList(data: any): TournamentSummary[] {
  if (Array.isArray(data)) return data;
  const wrapped = data?.value ?? data?.Value ?? data?.tournaments;
  return Array.isArray(wrapped) ? wrapped : [];
}

export interface TournamentSummary {
  tournament_id: number;
  name: string;
  entry_fee_lamports: number;
  platform_fee_lamports?: number;
  prize_pool: number;
  max_players: number;
  registered: number;
  status: string;
  is_private?: boolean;
  is_tournament?: boolean;
  source?: string;
  usdc_mint?: string | null;
  min_elo?: number;
  max_elo?: number;
  format?: string;
  scheduled_at?: number | null;
}

export interface OfflineTournamentSummary {
  tournament_id: string;
  name: string;
  format: "single_elimination" | "swiss" | string;
  status: "draft" | "published" | "active" | "completed" | "cancelled" | string;
  revision: number;
  updated_at: number;
  participants: string[];
}

export interface OfflineTournamentRecord extends OfflineTournamentSummary {
  state: any;
  created_at: number;
}

export interface CreateOfflineTournamentRequest {
  tournament_id: string;
  name: string;
  format: "single_elimination" | "swiss";
  state: any;
}

export interface UpdateOfflineTournamentRequest {
  status: "draft" | "published" | "active" | "completed" | "cancelled" | string;
  state: any;
  revision: number;
}

export interface CreateTournamentRequest {
  /** Omit to let the backend assign one; set only to resume a half-finished setup. */
  tournament_id?: number;
  name: string;
  entry_fee_lamports: number;
  platform_fee_lamports: number;
  max_players: 2 | 4 | 8 | 16 | 32 | 64 | 128 | 256;
  format: "SingleElimination" | "Swiss";
  swiss_rounds?: number;
  elo_min?: number;
  elo_max?: number;
  min_players?: number;
  prize_shares?: [number, number, number, number, number, number, number, number, number, number];
  winner_takes_all?: boolean;
  scheduled_at?: number;
  kyc_required?: boolean;
  /** Set to make the tournament private — players must supply it to register. */
  password?: string;
  /** Mint of a sponsored USDC prize; send all three USDC fields or none. */
  usdc_mint?: string;
  /** The wallet that funds the USDC prize from its own balance. */
  usdc_sponsor?: string;
  /** The USDC prize as a decimal amount, such as "500". */
  usdc_prize?: string;
  /** "Who may enter": checked games a wallet needs. 0 or omitted is an open event. */
  checked_games_needed?: number;
}

/** One game's anti-cheat result, as the prize hold sees it. */
export type GameCheck =
  | { result: "pending" }
  | { result: "clean" }
  | { result: "too_short"; plies: number }
  | { result: "not_checked"; reason: string }
  | { result: "review" }
  | { result: "flag"; wallets: string[] };

export type HoldReason =
  | { reason: "unchecked"; games: number[] }
  | { reason: "not_checked"; games: number[] }
  | { reason: "review"; games: number[] }
  | { reason: "flagged"; games: number[]; wallets: string[] }
  | { reason: "ended_early"; games: number[] }
  | { reason: "report_window"; until: number }
  | { reason: "needs_approval" }
  | { reason: "kept_by_admin" }
  | { reason: "lookup_failed"; error: string };

export interface HeldPrizeEvent {
  tournament_id: number;
  name: string;
  prize_pool: number;
  usdc_prize_units: number;
  large: boolean;
  completed_at: number | null;
  held_since: number | null;
  report_window_ends_at: number | null;
  approved: boolean;
  kept: boolean;
  release: boolean;
  reasons: HoldReason[];
  games: { game_id: number; check: GameCheck }[];
  /** Players removed from the prizes for fair play reasons. */
  removed?: string[];
}

export type WagerDecision = "as_played" | "white" | "black" | "draw";

export interface PlayerReport {
  id: number;
  reporter: string;
  reported: string;
  game_id: string;
  reason: string;
  created_at: number;
  /** Different wallets that reported this player. */
  reporters_total: number;
}

/** Something a person has to look at beyond one game's engine result. */
export interface FairPlayCase {
  id: number;
  kind: string;
  game_id: string | null;
  tournament_id: number | null;
  wallets: string[];
  note: string;
  status: "open" | "closed";
  decision: string | null;
  decision_note: string | null;
  decided_by: string | null;
  decided_at: number | null;
  opened_at: number;
}

export type CaseDecision = "no_action" | "confirmed";

export type AppealDecision = "decision_stands" | "decision_changed";

export interface FairPlayAppeal {
  id: number;
  subject: string;
  wallet: string;
  body: string;
  status: "open" | "decision_stands" | "decision_changed";
  decision_note: string | null;
  decided_at: number | null;
  created_at: number;
}

export interface FairPlayMessage {
  id: number;
  subject: string;
  wallet: string;
  author: "player" | "admin";
  kind: "statement" | "message" | "decision";
  body: string;
  created_at: number;
}

export interface CaseMove {
  ply: number;
  uci: string;
  san: string | null;
  fen_after: string | null;
  player: string;
  at: number;
  think_ms: number | null;
  left_window: boolean | null;
}

export interface CaseEval {
  ply: number;
  move_uci: string;
  cpl: number;
  is_t1: boolean;
}

export interface EarlierGame {
  game_id: string;
  opponent: string;
  result: "win" | "loss" | "draw";
  plies: number;
  wager_lamports: number;
  tournament_id: number | null;
  ended_at: number;
  verdict: string | null;
}

/** The case screen's data. A game file has moves and players; an event file has games. */
export interface CaseFile {
  subject: string;
  game_id?: string;
  tournament_id?: number;
  name?: string | null;
  result?: { white: string; black: string; winner: string | null; plies: number; wager_lamports: number; tournament_id: number | null; white_elo: number; black_elo: number; ended_at: number } | null;
  moves?: CaseMove[];
  verdicts?: { engine: string; analysed_at: number; white: { wallet: string; verdict: string; score: number; signals: Record<string, unknown> }; black: { wallet: string; verdict: string; score: number; signals: Record<string, unknown> } }[];
  evals?: CaseEval[] | null;
  hold?: HeldWager | null;
  links?: string[];
  players?: { wallet: string; earlier_games: EarlierGame[] }[] | string[];
  removed?: string[];
  games?: { game_id: string; check: { result: string } }[];
  cases: FairPlayCase[];
  messages: FairPlayMessage[];
  appeals: FairPlayAppeal[];
}

export interface HeldWager {
  game_id: string;
  white: string;
  black: string;
  winner: string | null;
  wager_lamports: number;
  reason: string;
  held_at: number;
  hold_sig: string | null;
  decision?: string | null;
  decided_at?: number | null;
}
