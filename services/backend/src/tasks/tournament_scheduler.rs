use crate::signing::storage::tournament::{TournamentRecord, TournamentStatus, TournamentStore};
use crate::signing::swiss::{SwissService, SwissServiceError};
use solana_sdk::signature::{Keypair, Signer};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};
use xfchess_braid_server::{bridge, ResourceHub};

pub const TOURNAMENT_TRIGGER_CHANNEL_SIZE: usize = 256;

/// Players needed before the event may start, here and on-chain. The program only
/// starts a single-elimination bracket when it is completely full, so a partial
/// bracket is never a startable state, whatever was asked for.
pub fn min_players_to_start(swiss: bool, requested: Option<u16>, max_players: u16) -> u16 {
    if swiss {
        requested.unwrap_or_else(|| max_players.min(8))
    } else {
        max_players
    }
}

fn default_min_players(tournament: &TournamentRecord) -> usize {
    usize::from(min_players_to_start(
        tournament.is_swiss(),
        tournament.min_players,
        tournament.max_players,
    ))
}

#[derive(Debug, Clone)]
pub enum TournamentTrigger {
    CheckStart {
        tournament_id: u64,
    },
    PlayerJoined {
        tournament_id: u64,
        player_count: usize,
    },
    AdminStart {
        tournament_id: u64,
    },
    ScheduledStart {
        tournament_id: u64,
    },
    FillGraceExpired {
        tournament_id: u64,
    },
}

pub struct TournamentScheduler {
    store: TournamentStore,
    trigger_tx: mpsc::Sender<TournamentTrigger>,
    trigger_rx: mpsc::Receiver<TournamentTrigger>,
    fill_timers: HashMap<u64, JoinHandle<()>>,
    braid_hub: Option<Arc<ResourceHub>>,
    swiss: Option<Arc<SwissService>>,
    on_chain: Option<OnChainConfig>,
    /// On-chain registrations the roster refused, logged once each.
    roster_refusals: std::collections::HashSet<(u64, String)>,
}

struct OnChainConfig {
    program_id: String,
    rpc_url: String,
    /// Signs every tournament transaction. Tournaments are also created with this
    /// wallet as their `host_treasury`, which the program checks on start and cancel.
    vps_authority: Arc<Keypair>,
}

impl TournamentScheduler {
    fn cancellation_service(
        &self,
    ) -> Option<crate::signing::tournament_operations::CancellationService> {
        let config = self.on_chain.as_ref()?;
        Some(crate::signing::tournament_operations::CancellationService {
            store: self.store.clone(),
            rpc_url: config.rpc_url.clone(),
            program_id: config.program_id.parse().ok()?,
            host_treasury: config.vps_authority.pubkey(),
            authority: config.vps_authority.clone(),
        })
    }
    pub fn new(store: TournamentStore) -> (Self, mpsc::Sender<TournamentTrigger>) {
        let (trigger_tx, trigger_rx) = mpsc::channel(TOURNAMENT_TRIGGER_CHANNEL_SIZE);
        (
            Self {
                store,
                trigger_tx: trigger_tx.clone(),
                trigger_rx,
                fill_timers: HashMap::new(),
                braid_hub: None,
                swiss: None,
                on_chain: None,
                roster_refusals: std::collections::HashSet::new(),
            },
            trigger_tx,
        )
    }

    pub fn set_braid_hub(&mut self, hub: Arc<ResourceHub>) {
        self.braid_hub = Some(hub);
    }

    /// Lets the scheduler pair a Swiss event's first round when it starts one.
    pub fn set_swiss(&mut self, swiss: Arc<SwissService>) {
        self.swiss = Some(swiss);
    }

    pub fn set_on_chain(
        &mut self,
        program_id: String,
        rpc_url: String,
        vps_authority: Arc<Keypair>,
    ) {
        self.on_chain = Some(OnChainConfig {
            program_id,
            rpc_url,
            vps_authority,
        });
    }

    pub async fn run(mut self, shutdown: crate::infrastructure::shutdown::Shutdown) {
        info!("[tournament-scheduler] Async-fill scheduler started");
        let mut reconciliation = tokio::time::interval(Duration::from_secs(30));
        loop {
            let trigger = tokio::select! {
                biased;
                () = shutdown.wait_for_request() => break,
                trigger = self.trigger_rx.recv() => match trigger { Some(trigger) => trigger, None => break },
                _ = reconciliation.tick() => {
                    if let Some(service) = self.cancellation_service() {
                        if let Err(e) = service.reconcile_pending().await {
                            error!("[tournament-scheduler] cancellation recovery failed: {}", e);
                        }
                    }
                    self.sync_rosters_from_chain().await;
                    self.start_full_events().await;
                    continue;
                }
            };
            match trigger {
                TournamentTrigger::CheckStart { tournament_id } => {
                    self.sync_roster_from_chain(tournament_id).await;
                    self.try_scheduled_start(tournament_id).await;
                }
                TournamentTrigger::PlayerJoined {
                    tournament_id,
                    player_count,
                } => {
                    self.handle_player_joined(tournament_id, player_count).await;
                }
                TournamentTrigger::AdminStart { tournament_id } => {
                    self.abort_fill_timer(tournament_id);
                    self.sync_roster_from_chain(tournament_id).await;
                    self.start_tournament(tournament_id).await;
                }
                TournamentTrigger::ScheduledStart { tournament_id } => {
                    self.sync_roster_from_chain(tournament_id).await;
                    self.try_scheduled_start(tournament_id).await;
                }
                TournamentTrigger::FillGraceExpired { tournament_id } => {
                    self.fill_timers.remove(&tournament_id);
                    self.handle_fill_grace_expired(tournament_id).await;
                }
            }
        }
    }

    const FILL_GRACE_SECS: u64 = 5 * 60;

    const GRACE_SECS: i64 = 10 * 60;

    fn abort_fill_timer(&mut self, tournament_id: u64) {
        if let Some(handle) = self.fill_timers.remove(&tournament_id) {
            handle.abort();
            info!(
                "[tournament-scheduler] Cancelled fill-grace timer for tournament {}",
                tournament_id
            );
        }
    }

    /// Every open event's roster, caught up with the chain.
    async fn sync_rosters_from_chain(&mut self) {
        for t in self.store.with_status(TournamentStatus::Registration).await {
            self.sync_roster_from_chain(t.tournament_id).await;
        }
    }

    /// Adds wallets registered on-chain but missing from the stored roster: a Blink
    /// sign-up whose client never made its confirmation call, or a registration sent
    /// straight to the program. The chain is the record of who signed up and paid, so
    /// nothing a client says is needed. Invite-only events are skipped, since their
    /// password cannot be checked here; the ban list applies as for any sign-up.
    async fn sync_roster_from_chain(&mut self, tournament_id: u64) {
        use crate::signing::routes::tournament::{
            admit_registered_player, AdmissionRefusal, JoinPassword,
        };

        let Some(config) = &self.on_chain else {
            return;
        };
        let Some(record) = self.store.get(tournament_id).await else {
            return;
        };
        if record.status != TournamentStatus::Registration
            || record.password_hash.is_some()
            || record.is_full()
        {
            return;
        }
        let Ok(program_id) = config.program_id.parse::<solana_sdk::pubkey::Pubkey>() else {
            return;
        };
        let rpc_url = config.rpc_url.clone();
        let max_players = record.max_players;
        let read = tokio::task::spawn_blocking(move || {
            let rpc = crate::signing::solana::make_rpc(&rpc_url).map_err(|e| e.to_string())?;
            crate::signing::solana::tournament_account::fetch_registered_players(
                &rpc,
                &program_id,
                tournament_id,
                max_players,
            )
        })
        .await;
        let on_chain = match read {
            Ok(Ok(players)) => players,
            // Not created on-chain yet, or the RPC failed: the next tick tries again.
            Ok(Err(e)) => {
                debug!("[tournament-scheduler] roster of {tournament_id} not read: {e}");
                return;
            }
            Err(_) => return,
        };
        for registered in on_chain {
            let wallet = registered.wallet.to_string();
            if record.players.contains(&wallet) {
                continue;
            }
            match admit_registered_player(
                &self.store,
                tournament_id,
                &registered.wallet,
                registered.elo,
                JoinPassword::Unavailable,
                None,
            )
            .await
            {
                Ok(player_count) => {
                    info!(
                        "[tournament-scheduler] {wallet} registered for {tournament_id} on-chain; \
                         added to the roster ({player_count} players)"
                    );
                    self.handle_player_joined(tournament_id, player_count).await;
                }
                Err(AdmissionRefusal::AlreadyRegistered) => {}
                // The event started, filled or went away while syncing.
                Err(
                    AdmissionRefusal::NotInRegistration
                    | AdmissionRefusal::Full
                    | AdmissionRefusal::NotFound,
                ) => break,
                Err(refusal) => {
                    if self.roster_refusals.insert((tournament_id, wallet.clone())) {
                        warn!(
                            "[tournament-scheduler] {wallet} is registered for {tournament_id} \
                             on-chain but kept off the roster: {refusal:?}"
                        );
                    }
                }
            }
        }
    }

    async fn handle_player_joined(&mut self, tournament_id: u64, player_count: usize) {
        let tournament = match self.store.get(tournament_id).await {
            Some(t) => t,
            None => return,
        };

        if tournament.status != TournamentStatus::Registration || tournament.scheduled_at.is_some()
        {
            return;
        }

        let max = tournament.max_players as usize;
        let min = default_min_players(&tournament);

        if player_count >= max {
            // Bracket is completely full — fire immediately.
            self.abort_fill_timer(tournament_id);
            info!(
                "[tournament-scheduler] Tournament {} filled ({}/{}). Bracket fires now.",
                tournament_id, player_count, max
            );
            self.start_tournament(tournament_id).await;
        } else if player_count >= min && !self.fill_timers.contains_key(&tournament_id) {
            // Hit minimum threshold for the first time — start fill-grace countdown.
            let remaining = max - player_count;
            info!(
                "[tournament-scheduler] Tournament {} hit min players ({}/{}) — {} more could join. \
                 Fill-grace timer: {}s.",
                tournament_id, player_count, max, remaining, Self::FILL_GRACE_SECS
            );
            let tx = self.trigger_tx.clone();
            let handle = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(TournamentScheduler::FILL_GRACE_SECS)).await;
                let _ = tx
                    .send(TournamentTrigger::FillGraceExpired { tournament_id })
                    .await;
            });
            self.fill_timers.insert(tournament_id, handle);
        }
    }

    async fn handle_fill_grace_expired(&self, tournament_id: u64) {
        let tournament = match self.store.get(tournament_id).await {
            Some(t) => t,
            None => return,
        };

        if tournament.status != TournamentStatus::Registration {
            return;
        }

        let min = default_min_players(&tournament);
        let count = tournament.players.len();

        if count >= min {
            info!(
                "[tournament-scheduler] Fill-grace expired for tournament {} ({}/{} players). Starting.",
                tournament_id, count, tournament.max_players
            );
            self.start_tournament(tournament_id).await;
        } else {
            info!(
                "[tournament-scheduler] Fill-grace expired for tournament {} but only {}/{} players — keeping open.",
                tournament_id, count, min
            );
        }
    }

    async fn try_scheduled_start(&self, tournament_id: u64) {
        let now = chrono::Utc::now().timestamp();
        let tournament = match self.store.get(tournament_id).await {
            Some(t) => t,
            None => {
                warn!(
                    "[tournament-scheduler] Tournament {} not found",
                    tournament_id
                );
                return;
            }
        };

        if tournament.status != TournamentStatus::Registration {
            return;
        }

        let min = default_min_players(&tournament);
        let count = tournament.players.len();

        match tournament.scheduled_at {
            Some(scheduled_at) if now >= scheduled_at => {
                if count >= min {
                    self.start_tournament(tournament_id).await;
                } else if now >= scheduled_at + Self::GRACE_SECS {
                    warn!(
                        "[tournament-scheduler] Tournament {} past grace ({}/{} min). Cancelling.",
                        tournament_id, count, min
                    );
                    if let Some(service) = self.cancellation_service() {
                        if let Err(e) = service
                            .cancel(
                                tournament_id,
                                "scheduler",
                                "Minimum player deadline expired",
                            )
                            .await
                        {
                            error!(
                                "[tournament-scheduler] cancellation pending for {}: {}",
                                tournament_id, e
                            );
                        }
                    } else {
                        warn!("[tournament-scheduler] cancellation requires chain configuration; keeping {} open", tournament_id);
                    }
                } else {
                    info!(
                        "[tournament-scheduler] Tournament {} past scheduled_at, within grace ({}/{} min). Waiting.",
                        tournament_id, count, min
                    );
                }
            }
            _ => {}
        }
    }

    /// Starts events that filled up but are still in registration: the start failed,
    /// or the server restarted before it ran.
    async fn start_full_events(&self) {
        for t in self.store.with_status(TournamentStatus::Registration).await {
            if t.scheduled_at.is_none() && t.is_full() {
                self.start_tournament(t.tournament_id).await;
            }
        }
    }

    async fn start_tournament(&self, tournament_id: u64) {
        if let Ok(operations) =
            crate::signing::tournament_operations::list(self.store.pool(), tournament_id).await
        {
            if operations
                .iter()
                .any(|op| op.action == "cancel_tournament" && op.status != "failed")
            {
                return;
            }
        } else {
            return;
        }
        let Some(record) = self.store.get(tournament_id).await else {
            return;
        };
        if let Some(cfg) = &self.on_chain {
            // Draw the bracket the store will keep, so the chain gets the very same
            // one. A Swiss event has no bracket: its rounds are paired off-chain and
            // reported per board.
            let mut started = record.clone();
            if let Err(e) = started.start() {
                warn!(
                    "[tournament-scheduler] Tournament {} cannot start: {}",
                    tournament_id, e
                );
                return;
            }
            let bracket = started.elimination().cloned();
            let max_players = record.max_players;
            let usdc_entry_fee = record.has_usdc_entry_fee();
            let program_id_str = cfg.program_id.clone();
            let rpc_url = cfg.rpc_url.clone();
            let authority = cfg.vps_authority.clone();

            let result = tokio::task::spawn_blocking(move || {
                use crate::signing::solana::tournament_account::{
                    fetch_tournament_status, TOURNAMENT_STATUS_ACTIVE,
                    TOURNAMENT_STATUS_REGISTRATION,
                };
                use crate::signing::solana::{make_rpc, sign_and_submit, start_tournament_ix};
                use solana_sdk::pubkey::Pubkey;
                use std::str::FromStr;

                let program_id = Pubkey::from_str(&program_id_str)
                    .map_err(|e| format!("bad program_id: {e}"))?;
                let rpc = make_rpc(&rpc_url).map_err(|error| error.to_string())?;

                // An earlier attempt may have landed the start and then failed on the
                // bracket, so each step runs only if the chain still needs it.
                match fetch_tournament_status(&rpc, &program_id, tournament_id)? {
                    TOURNAMENT_STATUS_REGISTRATION => {
                        let ix = start_tournament_ix(
                            &program_id,
                            tournament_id,
                            max_players,
                            &authority.pubkey(),
                            &authority.pubkey(),
                            usdc_entry_fee,
                        );
                        if usdc_entry_fee {
                            // The start pays the entry fees to the host.
                            crate::signing::solana::usdc_accounts::ensure_usdc_accounts(
                                &rpc,
                                &authority,
                                &[authority.pubkey()],
                            )
                            .map_err(|e| format!("host USDC account: {e:#}"))?;
                        }
                        sign_and_submit(&rpc, &authority, &[ix])
                            .map_err(|e| format!("start_tournament tx: {e}"))?;
                    }
                    TOURNAMENT_STATUS_ACTIVE => {}
                    status => return Err(format!("on-chain status {status} cannot start")),
                }
                if let Some(bracket) = bracket {
                    crate::signing::elimination::chain::initialize_matches(
                        &rpc,
                        &program_id,
                        &authority,
                        tournament_id,
                        &bracket,
                    )?;
                }
                Ok::<(), String>(())
            })
            .await;

            match result {
                Ok(Ok(())) => info!(
                    "[tournament-scheduler] On-chain start confirmed for tournament {}",
                    tournament_id
                ),
                Ok(Err(e)) => {
                    error!(
                        "[tournament-scheduler] On-chain start failed for tournament {}: {}",
                        tournament_id, e
                    );
                    return;
                }
                Err(e) => {
                    error!(
                        "[tournament-scheduler] spawn_blocking panicked for tournament {}: {}",
                        tournament_id, e
                    );
                    return;
                }
            }
        }

        if let Err(e) = self.store.start_tournament(tournament_id).await {
            warn!(
                "[tournament-scheduler] Failed to start tournament {}: {}",
                tournament_id, e
            );
            return;
        }

        // A Swiss event plays as soon as round 1 is paired (the admin's
        // initialize-swiss route may have paired it already).
        if record.is_swiss() {
            match self.swiss.as_ref() {
                Some(swiss) => match swiss.start_round(tournament_id).await {
                    Ok(round) => info!(
                        "[tournament-scheduler] Tournament {} round {} paired",
                        tournament_id, round.round
                    ),
                    Err(SwissServiceError::RoundIncomplete(_)) => {}
                    Err(e) => error!(
                        "[tournament-scheduler] Tournament {} round 1 not paired: {}",
                        tournament_id, e
                    ),
                },
                None => warn!(
                    "[tournament-scheduler] No Swiss service — tournament {} round 1 not paired",
                    tournament_id
                ),
            }
        }

        let player_count = self
            .store
            .get(tournament_id)
            .await
            .map(|t| t.players.len() as u16)
            .unwrap_or(0);
        let started_at = chrono::Utc::now().timestamp();

        info!(
            "[tournament-scheduler] Tournament {} started with {} players",
            tournament_id, player_count
        );

        // Publish the started state as a durable resource so late subscribers see it.
        let Some(hub) = &self.braid_hub else {
            warn!(
                "[tournament-scheduler] No Braid hub — tournament {} start not published",
                tournament_id
            );
            return;
        };
        bridge::push_bracket_fired(hub, tournament_id, player_count, started_at);
        info!(
            "[tournament-scheduler] Published bracket start for tournament {}",
            tournament_id
        );
    }
}

pub fn spawn_tournament_scheduler(
    store: TournamentStore,
    braid_hub: Option<Arc<ResourceHub>>,
    swiss: Option<Arc<SwissService>>,
    on_chain: Option<(String, String, Arc<Keypair>)>,
    shutdown: &crate::infrastructure::shutdown::Shutdown,
) -> mpsc::Sender<TournamentTrigger> {
    let (mut scheduler, trigger_tx) = TournamentScheduler::new(store.clone());
    if let Some(hub) = braid_hub {
        scheduler.set_braid_hub(hub);
    }
    if let Some(swiss) = swiss {
        scheduler.set_swiss(swiss);
    }
    if let Some((program_id, rpc_url, authority)) = on_chain {
        scheduler.set_on_chain(program_id, rpc_url, authority);
    }
    shutdown.spawn(scheduler.run(shutdown.clone()));
    spawn_scheduled_start_ticker(store, trigger_tx.clone());
    trigger_tx
}

const PRIZE_DISTRIBUTION_TICK: Duration = Duration::from_secs(60);

/// What one distributor pass did for a tournament.
enum Distribution {
    Paid(solana_sdk::signature::Signature),
    /// Winners claimed every funded place themselves.
    NothingOwed,
}

pub fn spawn_prize_distributor(
    store: TournamentStore,
    pool: sqlx::SqlitePool,
    on_chain: Option<(String, String, Arc<Keypair>)>,
    shutdown: &crate::infrastructure::shutdown::Shutdown,
) {
    use crate::telemetry::worker_metrics;
    use std::sync::atomic::Ordering;

    let Some((program_id_str, rpc_url, authority)) = on_chain else {
        info!("[prize-distributor] No on-chain config — distributor not started");
        return;
    };
    let stop = shutdown.clone();
    shutdown.spawn(async move {
        info!(
            "[prize-distributor] Auto prize distribution: {}s interval",
            PRIZE_DISTRIBUTION_TICK.as_secs()
        );
        let mut ticker = tokio::time::interval(PRIZE_DISTRIBUTION_TICK);
        ticker.tick().await; // skip immediate first tick

        while stop.tick(&mut ticker).await {
            worker_metrics::PRIZE_DISTRIBUTOR_LAST_TICK_UNIX.store(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                Ordering::Relaxed,
            );
            for t in store.awaiting_prizes().await {
                if stop.requested() {
                    return;
                }
                // The event only finishes on chain once the fair play checks release it,
                // so this is normally already true. Checked again so that nothing is
                // pushed out for an event an admin has since chosen to keep holding.
                let now = chrono::Utc::now().timestamp();
                let decision = crate::signing::fair_play::release_decision(&pool, &t, now).await;
                if !decision.release {
                    worker_metrics::PRIZE_DISTRIBUTION_HELD_TOTAL.fetch_add(1, Ordering::Relaxed);
                    info!(
                        "[prize-distributor] Tournament {} held by the fair play checks",
                        t.tournament_id
                    );
                    continue;
                }

                let tournament_id = t.tournament_id;
                let program_id_str = program_id_str.clone();
                let rpc_url = rpc_url.clone();
                let authority = authority.clone();
                let result = tokio::task::spawn_blocking(move || {
                    use crate::signing::solana::tournament_account::fetch_prize_ledger;
                    use crate::signing::solana::{
                        distribute_tournament_prizes_ix, make_rpc, sign_and_submit,
                    };
                    use solana_sdk::pubkey::Pubkey;
                    use std::str::FromStr;

                    let program_id = Pubkey::from_str(&program_id_str)
                        .map_err(|e| format!("bad program_id: {e}"))?;
                    let rpc = make_rpc(&rpc_url).map_err(|error| error.to_string())?;
                    // The program pays every funded, unclaimed place in one
                    // instruction and rejects any other wallet list, so the list
                    // comes from the chain: places, shares and claimed bits.
                    let ledger = fetch_prize_ledger(&rpc, &program_id, tournament_id)?;
                    let wallets = ledger.unpaid_wallets();
                    let usdc_mint = ledger
                        .usdc_prize_mint
                        .filter(|_| ledger.has_funded_usdc_prize());
                    if wallets.is_empty() {
                        if let Some(mint) = usdc_mint {
                            settle_usdc_remainder(
                                &rpc,
                                &program_id,
                                tournament_id,
                                &authority,
                                &mint,
                                &ledger,
                            )?;
                        }
                        return Ok(Distribution::NothingOwed);
                    }
                    if let Some(mint) = usdc_mint {
                        // A USDC prize pays each place its USDC and SOL shares together.
                        let signature = distribute_usdc(
                            &rpc,
                            &program_id,
                            tournament_id,
                            &authority,
                            &mint,
                            &wallets,
                        )?;
                        let paid = fetch_prize_ledger(&rpc, &program_id, tournament_id)?;
                        settle_usdc_remainder(
                            &rpc,
                            &program_id,
                            tournament_id,
                            &authority,
                            &mint,
                            &paid,
                        )?;
                        return Ok(Distribution::Paid(signature));
                    }
                    let ix = distribute_tournament_prizes_ix(
                        &program_id,
                        tournament_id,
                        &authority.pubkey(),
                        &wallets,
                    );
                    sign_and_submit(&rpc, &authority, &[ix])
                        .map(Distribution::Paid)
                        .map_err(|e| format!("distribute tx: {e}"))
                })
                .await;

                match result {
                    Ok(Ok(Distribution::Paid(sig))) => {
                        worker_metrics::PRIZE_DISTRIBUTED_TOTAL.fetch_add(1, Ordering::Relaxed);
                        info!(
                            "[prize-distributor] Tournament {} prizes distributed, sig {}",
                            tournament_id, sig
                        );
                        store
                            .update(tournament_id, |t| t.prizes_distributed = true)
                            .await;
                    }
                    Ok(Ok(Distribution::NothingOwed)) => {
                        info!(
                            "[prize-distributor] Tournament {}: every funded place is already claimed",
                            tournament_id
                        );
                        store
                            .update(tournament_id, |t| t.prizes_distributed = true)
                            .await;
                    }
                    Ok(Err(e)) => warn!(
                        "[prize-distributor] Tournament {} distribution failed (will retry): {}",
                        tournament_id, e
                    ),
                    Err(e) => error!(
                        "[prize-distributor] spawn_blocking panicked for tournament {}: {}",
                        tournament_id, e
                    ),
                }
            }
        }
    });
}

/// Token accounts created per transaction before a USDC payout; keeps each
/// transaction well inside the size limit.
const USDC_ACCOUNTS_PER_TX: usize = 4;

/// Pays every unpaid place its USDC share, creating winners' token accounts first.
fn distribute_usdc(
    rpc: &solana_client::rpc_client::RpcClient,
    program_id: &solana_sdk::pubkey::Pubkey,
    tournament_id: u64,
    authority: &Keypair,
    mint: &solana_sdk::pubkey::Pubkey,
    winners: &[solana_sdk::pubkey::Pubkey],
) -> Result<solana_sdk::signature::Signature, String> {
    use crate::signing::solana::sign_and_submit;
    use crate::signing::solana::usdc_prize::{
        create_associated_token_account_idempotent_ix, distribute_usdc_prizes_ix,
    };
    for batch in winners.chunks(USDC_ACCOUNTS_PER_TX) {
        let creates: Vec<_> = batch
            .iter()
            .map(|winner| {
                create_associated_token_account_idempotent_ix(&authority.pubkey(), winner, mint)
            })
            .collect();
        sign_and_submit(rpc, authority, &creates)
            .map_err(|e| format!("winner token accounts: {e}"))?;
    }
    let ix = distribute_usdc_prizes_ix(
        program_id,
        tournament_id,
        &authority.pubkey(),
        mint,
        winners,
    );
    sign_and_submit(rpc, authority, &[ix]).map_err(|e| format!("distribute USDC tx: {e}"))
}

/// Once every place is paid, closes the tournament and sends any USDC left in
/// escrow (unawarded places, rounding) back to the sponsor. Safe to repeat.
fn settle_usdc_remainder(
    rpc: &solana_client::rpc_client::RpcClient,
    program_id: &solana_sdk::pubkey::Pubkey,
    tournament_id: u64,
    authority: &Keypair,
    mint: &solana_sdk::pubkey::Pubkey,
    ledger: &crate::signing::solana::tournament_account::PrizeLedger,
) -> Result<(), String> {
    use crate::signing::solana::sign_and_submit;
    use crate::signing::solana::tournament_account::{
        TOURNAMENT_STATUS_CLOSED as STATUS_CLOSED, TOURNAMENT_STATUS_COMPLETED as STATUS_COMPLETED,
    };
    use crate::signing::solana::usdc_prize::{
        close_tournament_ix, create_associated_token_account_idempotent_ix,
        return_usdc_prize_remainder_ix, usdc_prize_escrow,
    };
    if !ledger.unpaid_wallets().is_empty() {
        return Ok(());
    }
    let escrow = usdc_prize_escrow(program_id, tournament_id, mint);
    let left = rpc
        .get_token_account_balance(&escrow)
        .map_err(|e| format!("USDC escrow balance: {e}"))?
        .amount
        .parse::<u64>()
        .unwrap_or(0);
    if left == 0 {
        return Ok(());
    }
    let sponsor = ledger.usdc_refund_recipient();
    let mut ixs = Vec::with_capacity(3);
    match ledger.status {
        STATUS_COMPLETED => ixs.push(close_tournament_ix(
            program_id,
            tournament_id,
            &authority.pubkey(),
        )),
        STATUS_CLOSED => {}
        status => {
            return Err(format!(
                "tournament status {status} cannot return a USDC remainder"
            ))
        }
    }
    ixs.push(create_associated_token_account_idempotent_ix(
        &authority.pubkey(),
        &sponsor,
        mint,
    ));
    ixs.push(return_usdc_prize_remainder_ix(
        program_id,
        tournament_id,
        &authority.pubkey(),
        mint,
        &sponsor,
    ));
    let signature =
        sign_and_submit(rpc, authority, &ixs).map_err(|e| format!("return USDC remainder: {e}"))?;
    info!(
        "[prize-distributor] Tournament {tournament_id}: {left} USDC base units returned to sponsor {sponsor}, sig {signature}"
    );
    Ok(())
}

const SCHEDULED_START_TICK: Duration = Duration::from_secs(30);

pub fn spawn_scheduled_start_ticker(
    store: TournamentStore,
    trigger_tx: mpsc::Sender<TournamentTrigger>,
) {
    tokio::spawn(async move {
        info!(
            "[tournament-scheduler] Scheduled-start ticker: {}s interval",
            SCHEDULED_START_TICK.as_secs()
        );
        let mut ticker = tokio::time::interval(SCHEDULED_START_TICK);
        ticker.tick().await; // skip immediate first tick to avoid startup race

        loop {
            ticker.tick().await;
            crate::telemetry::worker_metrics::TOURNAMENT_SCHEDULER_LAST_TICK_UNIX.store(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                std::sync::atomic::Ordering::Relaxed,
            );
            let now = chrono::Utc::now().timestamp();
            for t in store.with_status(TournamentStatus::Registration).await {
                let Some(scheduled_at) = t.scheduled_at else {
                    continue;
                };
                if now < scheduled_at {
                    continue;
                }
                let trigger = TournamentTrigger::ScheduledStart {
                    tournament_id: t.tournament_id,
                };
                if let Err(e) = trigger_tx.send(trigger).await {
                    warn!(
                        "[tournament-scheduler] Channel closed, dropping ScheduledStart for {}: {}",
                        t.tournament_id, e
                    );
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing::storage::tournament::{
        EliminationState, FormatState, ResultSource, SwissStorageData, TournamentFormat,
    };
    use anyhow::Context as _;

    #[test]
    fn a_bracket_starts_full_but_a_swiss_event_at_its_minimum() {
        let mut t = TournamentRecord::new(1, "t", 0);
        t.max_players = 16;
        assert_eq!(default_min_players(&t), 16);
        t.state = FormatState::for_format(&TournamentFormat::Swiss { rounds: 4 });
        assert_eq!(default_min_players(&t), 8);
        t.min_players = Some(5);
        assert_eq!(default_min_players(&t), 5);
    }

    async fn anticheat_migrated_pool() -> anyhow::Result<sqlx::SqlitePool> {
        Ok({
            let pool = sqlx::SqlitePool::connect("sqlite::memory:")
                .await
                .context("test setup failed")?;
            crate::infrastructure::migrate_session_db(&pool)
                .await
                .context("test setup failed")?;
            pool
        })
    }

    fn tournament_with_one_match(
        game_id: u64,
        completed_at: Option<i64>,
    ) -> anyhow::Result<TournamentRecord> {
        Ok({
            let mut t = TournamentRecord::new(1, "t", 0);
            t.completed_at = completed_at;
            t.usdc_prize_units = 1_000_000;
            t.status = crate::signing::storage::tournament::TournamentStatus::Completed;
            let mut bracket =
                EliminationState::draw(1, &["white".to_string(), "black".to_string()]);
            bracket.matches[0].game_id = Some(game_id);
            bracket
                .decide(1, 0, "white", "black", ResultSource::OnChain)
                .context("test setup failed")?;
            t.state = FormatState::Elimination(bracket);
            t
        })
    }

    /// The old gate paid an unchecked game after 15 minutes. Now it waits for a result,
    /// however long that takes, or for an admin.
    #[tokio::test]
    async fn an_unchecked_game_holds_the_prizes_however_long_ago_it_ended() -> anyhow::Result<()> {
        let pool = anticheat_migrated_pool().await?;
        let game_id = 555_u64;
        sqlx::query("INSERT INTO anticheat_queue (game_id) VALUES (?)")
            .bind(game_id.to_string())
            .execute(&pool)
            .await
            .context("test setup failed")?;

        let now = chrono::Utc::now().timestamp();
        let t = tournament_with_one_match(game_id, Some(now - 30 * 24 * 60 * 60))?;
        let decision = crate::signing::fair_play::release_decision(&pool, &t, now).await;
        assert!(
            !decision.release,
            "an unchecked game must never pay out by timeout"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_flag_outside_the_event_does_not_hold_it() -> anyhow::Result<()> {
        let pool = anticheat_migrated_pool().await?;
        sqlx::query(
            "INSERT INTO anticheat_verdicts
             (game_id, white_pubkey, black_pubkey, white_verdict, black_verdict,
              white_score, black_score, white_signals, black_signals)
             VALUES ('42', 'white', 'black', 'Flag', 'Clean', 0.9, 0.1, '{}', '{}'),
                    ('999', 'white', 'black', 'Clean', 'Clean', 0.1, 0.1, '{}', '{}')",
        )
        .execute(&pool)
        .await
        .context("test setup failed")?;

        let t = tournament_with_one_match(999, Some(0))?;
        let decision = crate::signing::fair_play::release_decision(&pool, &t, 1).await;
        assert!(decision.release, "{:?}", decision.reasons);
        Ok(())
    }

    #[tokio::test]
    async fn a_flagged_swiss_board_holds_the_event() -> anyhow::Result<()> {
        let pool = anticheat_migrated_pool().await?;
        let mut sd = SwissStorageData::new(1);
        sd.current_round = 1;
        sd.rounds = vec![swiss_pairing::SwissRound {
            round: 1,
            pairings: vec![swiss_pairing::Pairing {
                white: "cheater".into(),
                black: "honest".into(),
                board: 1,
            }],
            byes: vec![],
            float_downs: vec![],
            float_ups: vec![],
        }];
        let mut t = TournamentRecord::new(3, "t", 0);
        t.usdc_prize_units = 1_000_000;
        t.state = FormatState::Swiss(sd);
        let board_game =
            crate::signing::storage::tournament::TournamentStore::swiss_game_id(3, 1, 1)
                .context("test setup failed")?;
        sqlx::query(
            "INSERT INTO anticheat_verdicts
             (game_id, white_pubkey, black_pubkey, white_verdict, black_verdict,
              white_score, black_score, white_signals, black_signals)
             VALUES (?, 'cheater', 'honest', 'Flag', 'Clean', 0.9, 0.1, '{}', '{}')",
        )
        .bind(board_game.to_string())
        .execute(&pool)
        .await
        .context("test setup failed")?;

        let decision = crate::signing::fair_play::release_decision(&pool, &t, 1).await;
        assert!(!decision.release);
        assert!(decision.reasons.iter().any(|r| matches!(
            r,
            crate::signing::fair_play::HoldReason::Flagged { wallets, .. } if wallets == &["cheater"]
        )));
        Ok(())
    }
}
