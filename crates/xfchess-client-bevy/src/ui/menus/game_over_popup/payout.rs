use super::*;

#[derive(Resource, Debug, Clone, Default)]
pub struct GameOverPayoutInfo {
    pub wager_amount: u64,
    pub country_fee: u64,
    pub elo_fee: u64,
    pub rent_return: u64,
    pub operating_cost: u64,
    pub winning_prize: u64,
    pub is_draw: bool,

    // Identity
    pub player_color: Option<PieceColor>,
    pub local_player_pubkey: Option<String>,
    /// From the chain-verified pair; on-chain games only.
    pub opponent_wallet: Option<String>,
    pub game_id: u64,

    // Settlement
    pub payout_confirmed: bool,
    /// Why settlement is not confirmed yet, once the client's own
    /// finalization attempt has finished without on-chain proof.
    pub settlement_pending_reason: Option<String>,
    pub fee_breakdown_confirmed: bool,
    pub finalize_sig: Option<String>,
    pub settlement_started_at: Option<std::time::Instant>,

    // ELO / rating
    pub is_rated: bool,
    pub elo_before: u32,
    pub elo_after: u32,
    pub win_streak: u32,

    pub tournament_id: Option<u64>,
    pub usdc_mint: Option<String>,
    pub usdc_prize_usdc: Option<u64>,
}

impl GameOverPayoutInfo {
    pub(super) fn format_sol_usd(lamports: u64, usd_per_sol: Option<f64>) -> String {
        let sol = lamports as f64 / 1_000_000_000.0;
        let sol_str = Self::format_sol_dynamic(sol);
        match usd_per_sol.filter(|r| *r > 0.0) {
            Some(rate) => format!("${:.2} (≈{})", sol * rate, sol_str),
            None => sol_str,
        }
    }

    pub(super) fn format_sol_dynamic(sol: f64) -> String {
        if sol == 0.0 {
            "0 SOL".to_string()
        } else if sol.abs() >= 0.001 {
            format!("{:.3} SOL", sol)
        } else {
            format!("{:.6} SOL", sol)
        }
    }

    pub fn is_wager_game(&self) -> bool {
        self.wager_amount > 0
    }

    pub fn player_winnings(&self) -> u64 {
        if self.is_draw {
            self.wager_amount
                .saturating_sub(self.country_fee / 2)
                .saturating_sub(self.elo_fee / 2)
        } else {
            self.winning_prize
        }
    }

    pub fn settlement_elapsed(&self) -> u64 {
        self.settlement_started_at
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0)
    }

    pub fn elo_delta(&self) -> i32 {
        if self.elo_before == 0 || self.elo_after == 0 {
            return 0;
        }
        self.elo_after as i32 - self.elo_before as i32
    }
}

/// Where this player's report on the finished game stands.
#[derive(Default)]
pub enum ReportStatus {
    #[default]
    NotSent,
    Sending(u64, crate::core::net_task::Pending<bool>),
    Sent(u64),
    Failed(u64),
}

impl ReportStatus {
    /// Moves on when the request finishes, and forgets a report on another game.
    pub(super) fn update(&mut self, game_id: u64) {
        use crate::core::net_task::Poll;
        let next = match self {
            Self::NotSent => return,
            Self::Sending(id, _) | Self::Sent(id) | Self::Failed(id) if *id != game_id => {
                Self::NotSent
            }
            Self::Sending(id, request) => match request.poll() {
                Poll::Running => return,
                Poll::Ready(true) => Self::Sent(*id),
                Poll::Ready(false) | Poll::Lost => Self::Failed(*id),
            },
            Self::Sent(_) | Self::Failed(_) => return,
        };
        *self = next;
    }

    /// The button's text, hover text and whether it can be pressed.
    pub(super) fn button(&self) -> (&'static str, &'static str, bool) {
        match self {
            Self::NotSent => (
                "Report",
                "Ask XFChess to check this opponent's recent games for engine use",
                true,
            ),
            Self::Sending(..) => ("Reporting", "Sending your report.", false),
            Self::Sent(_) => (
                "Reported",
                "Thanks. XFChess will check this opponent's recent games.",
                false,
            ),
            Self::Failed(_) => (
                "Report",
                "Your report was not sent. Press to try again.",
                true,
            ),
        }
    }
}

#[cfg(feature = "solana")]
pub fn fetch_game_payout_info(
    game_over: Res<GameOverState>,
    solana_sync: Option<Res<crate::multiplayer::solana::addon::SolanaGameSync>>,
    competitive: Option<Res<crate::multiplayer::solana::addon::CompetitiveMatchState>>,
    mut payout_info: ResMut<GameOverPayoutInfo>,
    p2p: Option<Res<crate::multiplayer::network::p2p::P2PConnectionState>>,
    game_mode: Res<crate::core::GameMode>,
    causal: Option<Res<crate::multiplayer::types::CausalChainState>>,
) {
    if !game_over.is_game_over() {
        return;
    }

    *payout_info = GameOverPayoutInfo::default();
    if !crate::multiplayer::types::is_online_game_mode(*game_mode) {
        return;
    }
    payout_info.player_color = p2p.and_then(|p2p| p2p.player_color);

    if let Some(sync) = solana_sync {
        // Only games on chain have one; a free lobby game cannot be reported by wallet.
        payout_info.game_id = sync.game_id.unwrap_or(0);
        payout_info.opponent_wallet = causal
            .zip(sync.game_id)
            .zip(payout_info.player_color)
            .and_then(|((causal, game_id), color)| {
                causal.opponent_wallet(game_id, color).map(str::to_string)
            });
        if sync.wager_amount > 0 {
            payout_info.wager_amount = sync.wager_amount;
            // Settlement moves ratings only for stakes of at least MIN_RATED_WAGER_LAMPORTS.
            payout_info.is_rated =
                sync.wager_amount >= xfchess_game::constants::MIN_RATED_WAGER_LAMPORTS;

            if let Some(_comp) = competitive {
                // Show estimates until finalization supplies confirmed fees. Keep them
                // aligned with backend country-fee estimates and ELO_FEE_LAMPORTS.
                const ELO_FEE_LAMPORTS_ESTIMATE: u64 = 5_000;
                const COUNTRY_FEE_BPS_ESTIMATE: u64 = 100; // 1%
                const OPERATING_COST_ESTIMATE: u64 = 320_000; // ~DELEGATE+UNDELEGATE+ER session fee
                let total_pot = sync.wager_amount * 2;
                payout_info.country_fee = total_pot * COUNTRY_FEE_BPS_ESTIMATE / 10_000;
                payout_info.elo_fee = ELO_FEE_LAMPORTS_ESTIMATE;
                payout_info.operating_cost = OPERATING_COST_ESTIMATE;
                payout_info.rent_return = 2_280_000;
                payout_info.fee_breakdown_confirmed = false;
                payout_info.winning_prize = total_pot
                    .saturating_sub(payout_info.country_fee)
                    .saturating_sub(payout_info.elo_fee);
            }

            payout_info.is_draw = game_over.winner().is_none();
            payout_info.settlement_started_at = Some(std::time::Instant::now());
        }
    }
}

pub(super) fn open_url(url: &str) {
    let url = url.to_string();
    crate::core::net_task::spawn_detached("game_over_popup", move || {
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("cmd")
            .args(["/c", "start", "", &url])
            .spawn();
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(&url).spawn();
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
    });
}
