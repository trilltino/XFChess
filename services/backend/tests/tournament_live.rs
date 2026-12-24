//! Opt-in live devnet run of whole tournaments through the backend's own routes and
//! workers: an admin creates and funds each one, throwaway wallets register and play
//! their games on the rollup, and the workers settle the games, move the event on,
//! mirror it on-chain and pay the prizes.
//!
//! The backend runs in this process with the same wiring as `server::run`, on an
//! in-memory database. Nothing is submitted for the tournament by the test itself
//! except what a player's wallet or the admin panel would send.
//!
//! - XFCHESS_LIVE_FUNDER: a devnet keypair file holding at least 1 SOL.
//! - XFCHESS_LIVE_TOURNAMENT_AUTHORITY: the keypair file of the program's
//!   `vps_authority`, the only key that may create tournaments.
//! - STOCKFISH_PATH: an engine for the anti-cheat check that clears prizes.
//! - XFCHESS_LIVE_REVIEW (optional): the review key's file, for the appeal event, in
//!   which the review key removes a player from the prizes.
//!
//! The USDC scenarios mint their own six-decimal test token (devnet USDC comes only
//! from Circle's web faucet), name a throwaway sponsor wallet, and have it fund the
//! prize through the same Action the sponsor page uses.
//!
//! What is left in the throwaway wallets and what the authority did not spend goes
//! back to the funder. Rent of the tournament accounts stays on devnet.
//! Run cargo test -p backend --test tournament_live -- --ignored --nocapture.

mod common;
mod live;

use anyhow::{anyhow, bail, ensure, Context as _, Result};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use backend::infrastructure::{initialize_pools, run_migrations, spawn_background_tasks};
use backend::signing::orchestrator::{spawn_orchestrator, ChainConfig};
use backend::signing::solana::{
    self,
    tournament_account::{
        fetch_prize_ledger, TOURNAMENT_STATUS_CLOSED, TOURNAMENT_STATUS_COMPLETED,
    },
    usdc_prize::{
        associated_token_address, create_associated_token_account_idempotent_ix, TOKEN_PROGRAM_ID,
    },
};
use backend::signing::storage::tournament::{TournamentRecord, TournamentStatus, TournamentStore};
use backend::signing::{AppState, SigningConfig};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use live::players::{self, Action, Player, Turn};
use live::{send_as_wallet, PROGRAM_ID};
use serde_json::{json, Value};
use solana_client::rpc_client::RpcClient;
use solana_sdk::instruction::{AccountMeta, Instruction};
use solana_sdk::{
    pubkey::Pubkey,
    signature::{Keypair, Signature, Signer},
    transaction::Transaction,
};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::block_in_place;
use xfchess_client_solana::instructions as client;

const AUTHORITY_FUNDS: u64 = 500_000_000;
const PLAYER_FUNDS: u64 = 20_000_000;
const ENTRY_FEE: u64 = 1_000_000;
const PRIZE: u64 = 10_000_000;
/// The sponsored prize: 500 test USDC, in base units.
const USDC_PRIZE: u64 = 500_000_000;
const SPONSOR_FUNDS: u64 = 10_000_000;

/// A six-decimal test token standing in for USDC, and the sponsor holding it.
struct TestUsdc {
    mint: Pubkey,
    sponsor: Keypair,
}

impl TestUsdc {
    /// Creates the mint with `funder` as its authority and gives the sponsor
    /// 1000 tokens and a little SOL for fees.
    fn create(rpc: &RpcClient, funder: &Keypair) -> Result<Self> {
        let mint = Keypair::new();
        let sponsor = Keypair::new();
        let rent = rpc.get_minimum_balance_for_rent_exemption(82)?;
        let mut initialize = vec![20u8, 6];
        initialize.extend_from_slice(funder.pubkey().as_ref());
        initialize.push(0); // no freeze authority
        let mut mint_to = vec![7u8];
        mint_to.extend_from_slice(&(2 * USDC_PRIZE).to_le_bytes());
        let instructions = [
            solana_system_interface::instruction::create_account(
                &funder.pubkey(),
                &mint.pubkey(),
                rent,
                82,
                &TOKEN_PROGRAM_ID,
            ),
            Instruction {
                program_id: TOKEN_PROGRAM_ID,
                accounts: vec![AccountMeta::new(mint.pubkey(), false)],
                data: initialize,
            },
            create_associated_token_account_idempotent_ix(
                &funder.pubkey(),
                &sponsor.pubkey(),
                &mint.pubkey(),
            ),
            Instruction {
                program_id: TOKEN_PROGRAM_ID,
                accounts: vec![
                    AccountMeta::new(mint.pubkey(), false),
                    AccountMeta::new(
                        associated_token_address(&sponsor.pubkey(), &mint.pubkey()),
                        false,
                    ),
                    AccountMeta::new_readonly(funder.pubkey(), true),
                ],
                data: mint_to,
            },
            solana_system_interface::instruction::transfer(
                &funder.pubkey(),
                &sponsor.pubkey(),
                SPONSOR_FUNDS,
            ),
        ];
        let blockhash = rpc.get_latest_blockhash()?;
        let tx = Transaction::new_signed_with_payer(
            &instructions,
            Some(&funder.pubkey()),
            &[funder, &mint],
            blockhash,
        );
        solana::submit_signed_tx(rpc, &bincode::serialize(&tx)?)
            .context("create the test USDC mint")?;
        println!(
            "test USDC mint {}, sponsor {}",
            mint.pubkey(),
            sponsor.pubkey()
        );
        Ok(Self {
            mint: mint.pubkey(),
            sponsor,
        })
    }

    /// What `owner` holds of the test token; 0 without a token account.
    fn balance(&self, rpc: &RpcClient, owner: &Pubkey) -> u64 {
        rpc.get_token_account_balance(&associated_token_address(owner, &self.mint))
            .ok()
            .and_then(|amount| amount.amount.parse().ok())
            .unwrap_or(0)
    }
}

/// How a game goes. White always opens, so every game has moves on the rollup.
#[derive(Clone, Copy, Debug)]
enum Script {
    /// Under 10 half-moves: the fair play checks hold the prizes for a person to look at.
    WhiteMates,
    /// Long enough to be analysed; a clean result pays without anyone deciding.
    LongWhiteMates,
    LongBlackMates,
    LongAgreedDraw,
}

impl Script {
    fn moves(self) -> &'static [&'static str] {
        match self {
            Self::WhiteMates => &["e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6", "h5f7"],
            // Legall's mate, 13 half-moves.
            Self::LongWhiteMates => &[
                "e2e4", "e7e5", "g1f3", "d7d6", "f1c4", "c8g4", "b1c3", "g7g6", "f3e5", "g4d1",
                "c4f7", "e8e7", "c3d5",
            ],
            // A slow fool's mate, 10 half-moves.
            Self::LongBlackMates => &[
                "f2f3", "e7e5", "a2a3", "a7a6", "b2b3", "b7b6", "c2c3", "c7c6", "g2g4", "d8h4",
            ],
            Self::LongAgreedDraw => &[
                "e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "b1c3", "g8f6", "d2d3", "d7d6",
            ],
        }
    }

    fn agreed_draw(self) -> bool {
        matches!(self, Self::LongAgreedDraw)
    }

    fn seats(self) -> [Box<dyn Player>; 2] {
        players::scripted(&format!("{self:?}"), self.moves(), self.agreed_draw())
    }
}

/// Seats every game from the next script, in order.
fn lineup(
    scripts: impl IntoIterator<Item = Script>,
) -> impl FnMut([&Keypair; 2]) -> Result<[Box<dyn Player>; 2]> {
    let mut scripts = scripts.into_iter();
    move |_| {
        scripts
            .next()
            .map(Script::seats)
            .context("more games than planned")
    }
}

struct Live {
    app: common::TestApp,
    config: SigningConfig,
    rpc: RpcClient,
    program: Pubkey,
    funder: Keypair,
    players: Vec<Keypair>,
}

/// The backend as `server::run` wires it, minus the listener and the P2P node.
async fn start_backend(config: SigningConfig) -> Result<common::TestApp> {
    let pools = initialize_pools(
        &common::unique_db_url("session"),
        &common::unique_db_url("vault"),
    )
    .await?;
    run_migrations(&pools).await?;
    let store = TournamentStore::new(pools.session_pool.clone()).await?;
    let mut state = AppState::new_with_background_tasks(
        config.clone(),
        pools.session_pool.clone(),
        pools.vault_pool.clone(),
        Arc::new(store.clone()),
        false,
    )?;
    state.orchestrator_tx = Some(spawn_orchestrator(
        store,
        state.swiss_service.clone(),
        Some(ChainConfig {
            program_id: config.program_id.clone(),
            rpc_url: config.solana_rpc_url.clone(),
            authority: state.vps_authority.clone(),
        }),
        &state.shutdown,
    ));
    let (trigger, analysis) = spawn_background_tasks(state.clone(), config)?;
    state.tournament_trigger = Some(trigger);
    state.anticheat_queue = Some(analysis);

    let shared = Arc::new(state.clone());
    backend::tasks::settlement_worker::spawn_settlement_worker(shared.clone());
    backend::tasks::tournament_games::spawn_tournament_game_provisioner(shared);
    Ok(common::TestApp { state })
}

impl Live {
    async fn record(&self, id: u64) -> Result<TournamentRecord> {
        self.app
            .state
            .tournament_store
            .get(id)
            .await
            .with_context(|| format!("tournament {id} is not in the store"))
    }

    async fn admin(&self, uri: &str, body: &Value) -> Result<Value> {
        let (status, reply) = self.app.admin_request("POST", uri, Some(body)).await?;
        ensure!(status == StatusCode::OK, "POST {uri}: {status} {reply}");
        Ok(reply)
    }

    /// A request carrying `player`'s own sign-in token.
    async fn as_player(
        &self,
        player: &Keypair,
        method: &str,
        uri: &str,
        body: &Value,
    ) -> Result<(StatusCode, Value)> {
        let token = self.app.state.jwt.issue(&player.pubkey().to_string())?;
        let request = Request::builder()
            .uri(uri)
            .method(method)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(body)?))?;
        self.app.send(request).await
    }

    /// Creates a tournament, four seats unless `extra` says otherwise, and locks its
    /// prize, as the admin panel does.
    async fn create(&self, name: &str, mut extra: Value) -> Result<u64> {
        let body = extra.as_object_mut().context("extra must be an object")?;
        body.insert("name".into(), json!(name));
        body.entry("max_players").or_insert(json!(4));
        body.insert("platform_fee_lamports".into(), json!(0));
        let reply = self.admin("/admin/tournament/create", &extra).await?;
        let id = reply["tournament_id"].as_u64().context("no id in reply")?;
        println!("{name}: created tournament {id}");
        self.admin(
            &format!("/admin/tournament/{id}/fund-prize"),
            &json!({ "amount_lamports": PRIZE }),
        )
        .await?;
        println!("  prize locked");
        Ok(id)
    }

    /// Registers a player the way the website does: the backend builds the
    /// transaction, the wallet signs and sends it, the backend confirms it.
    async fn register(&self, id: u64, player: &Keypair) -> Result<()> {
        let wallet = player.pubkey().to_string();
        let uri = format!("/tournament/{id}/build-register-tx?player={wallet}&elo=1200");
        let (status, reply) = self.as_player(player, "GET", &uri, &json!({})).await?;
        ensure!(status == StatusCode::OK, "build register: {status} {reply}");
        let bytes = BASE64.decode(reply["transaction"].as_str().context("no transaction")?)?;
        let mut tx: Transaction = bincode::deserialize(&bytes)?;
        tx.try_sign(&[player], tx.message.recent_blockhash)?;
        let signature =
            block_in_place(|| solana::submit_signed_tx(&self.rpc, &bincode::serialize(&tx)?))
                .context("send registration")?;
        let body = json!({ "player": wallet, "elo": 1200, "signature": signature.to_string() });
        let (status, reply) = self
            .as_player(
                player,
                "POST",
                &format!("/tournament/{id}/confirm-join"),
                &body,
            )
            .await?;
        ensure!(status == StatusCode::OK, "confirm join: {status} {reply}");
        println!("  {} registered", &wallet[..6]);
        Ok(())
    }

    async fn wait_until(
        &self,
        id: u64,
        what: &str,
        limit: Duration,
        done: impl Fn(&TournamentRecord) -> bool,
    ) -> Result<TournamentRecord> {
        let end = Instant::now() + limit;
        loop {
            let t = self.record(id).await?;
            if done(&t) {
                return Ok(t);
            }
            ensure!(
                Instant::now() < end,
                "tournament {id}: gave up waiting for {what} (status {:?})",
                t.status
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// One game, through the routes the game client calls: both players open their
    /// session, White delegates, and each player records their own moves.
    async fn play(
        &self,
        id: u64,
        game_id: u64,
        seats: [&Keypair; 2],
        mut players: [Box<dyn Player>; 2],
    ) -> Result<()> {
        for (player, route) in seats
            .into_iter()
            .zip(["session-create-game", "session-join-game"])
        {
            let body = json!({ "game_id": game_id, "wallet_pubkey": player.pubkey().to_string() });
            let uri = format!("/api/tournament/{id}/{route}");
            let (status, reply) = self.as_player(player, "POST", &uri, &body).await?;
            ensure!(status == StatusCode::OK, "{route}: {status} {reply}");
        }
        let (status, reply) = self
            .as_player(
                seats[0],
                "POST",
                "/game/delegate",
                &json!({ "game_id": game_id }),
            )
            .await?;
        ensure!(status == StatusCode::OK, "delegate: {status} {reply}");

        let mut board = xfchess_rules::new_game();
        let mut moves: Vec<String> = Vec::new();
        let mut clock_ms = [600_000u64; 2];
        let ending = loop {
            if board.is_checkmate() {
                break "checkmate";
            }
            if board.is_stalemate() || board.is_insufficient_material() {
                break "draw by the rules";
            }
            ensure!(moves.len() < 400, "game {game_id} ran past 400 half-moves");
            let side = moves.len() % 2;
            let fen = board.fen();
            let turn = Turn {
                fen: &fen,
                ply: moves.len(),
                moves: &moves,
                clock_ms,
            };
            let action = block_in_place(|| players[side].play(&turn))?;
            match action {
                Action::Move {
                    uci,
                    think_ms,
                    report,
                } => {
                    ensure!(
                        board.is_legal_uci(&uci),
                        "{} played the illegal move {uci}",
                        players[side].name()
                    );
                    // The server times moves by when they arrive.
                    tokio::time::sleep(Duration::from_millis(think_ms.into())).await;
                    clock_ms[side] = clock_ms[side].saturating_sub(think_ms.into());
                    self.send_move(game_id, seats[side], moves.len(), &uci)
                        .await?;
                    if let Some(report) = report {
                        let body = json!({
                            "game_id": game_id,
                            "move_number": moves.len() + 1,
                            "color": if side == 0 { "white" } else { "black" },
                            "blurred": report.blurred,
                            "think_ms": report.think_ms,
                        });
                        let (status, reply) = self
                            .as_player(seats[side], "POST", "/telemetry/blur", &body)
                            .await?;
                        ensure!(status.is_success(), "telemetry: {status} {reply}");
                    }
                    board.play_uci(&uci).map_err(|e| anyhow!(e))?;
                    moves.push(uci);
                }
                Action::AgreeDraw => {
                    let er = solana::routing::er_rpc_for_game(&self.config, game_id)
                        .await
                        .map_err(|e| anyhow!(e))?;
                    let [white, black] = seats.map(Signer::pubkey);
                    block_in_place(|| -> Result<Signature> {
                        let offer = client::offer_draw_ix(self.program, game_id, white)?;
                        send_as_wallet(&er, seats[0], &[], &[offer]).context("offer draw")?;
                        let accept = client::accept_draw_ix(self.program, game_id, black)?;
                        send_as_wallet(&er, seats[1], &[], &[accept]).context("accept draw")
                    })?;
                    break "agreed draw";
                }
                Action::Resign => {
                    let er = solana::routing::er_rpc_for_game(&self.config, game_id)
                        .await
                        .map_err(|e| anyhow!(e))?;
                    let mover = seats[side];
                    block_in_place(|| -> Result<Signature> {
                        let resign = client::resign_ix(self.program, game_id, mover.pubkey())?;
                        send_as_wallet(&er, mover, &[], &[resign]).context("resign")
                    })?;
                    break "resignation";
                }
            }
        };
        println!(
            "  game {game_id}: {} (W, {}) v {} (B, {}), {} half-moves, {ending}",
            &seats[0].pubkey().to_string()[..6],
            players[0].name(),
            &seats[1].pubkey().to_string()[..6],
            players[1].name(),
            moves.len(),
        );
        Ok(())
    }

    async fn send_move(&self, game_id: u64, mover: &Keypair, ply: usize, uci: &str) -> Result<()> {
        let body = json!({
            "game_id": game_id,
            "move_uci": uci,
            "next_fen": "",
            "nonce": ply + 1,
            "mover_wallet": mover.pubkey().to_string(),
        });
        // The rollup needs a moment to pick up a game that was just delegated.
        let tries = if ply == 0 { 20 } else { 1 };
        let mut last = String::new();
        for attempt in 1..=tries {
            let (status, reply) = self.as_player(mover, "POST", "/move/record", &body).await?;
            if status == StatusCode::OK {
                return Ok(());
            }
            last = format!("{status} {reply}");
            if attempt < tries {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
        bail!("game {game_id} move {uci}: {last}")
    }

    /// Plays every game the backend assigns, in order, until the event is decided.
    async fn play_out(
        &self,
        id: u64,
        mut seat: impl FnMut([&Keypair; 2]) -> Result<[Box<dyn Player>; 2]>,
    ) -> Result<usize> {
        let end = Instant::now() + Duration::from_secs(3600);
        let mut played = HashSet::new();
        loop {
            let t = self.record(id).await?;
            if t.status == TournamentStatus::Completed {
                return Ok(played.len());
            }
            ensure!(
                Instant::now() < end,
                "tournament {id} stalled after {} games ({:?})",
                played.len(),
                t.status
            );
            for player in &self.players {
                let uri = format!("/tournament/{id}/my-match?player={}", player.pubkey());
                let (_, m) = self.app.get(&uri).await?;
                let (Some(game_id), Some(opponent)) =
                    (m["game_id"].as_u64(), m["opponent_pubkey"].as_str())
                else {
                    continue;
                };
                if m["your_color"] != json!("white") || !played.insert(game_id) {
                    continue;
                }
                let opponent = self
                    .players
                    .iter()
                    .find(|p| p.pubkey().to_string() == opponent)
                    .context("paired with an unknown wallet")?;
                let seats = [player, opponent];
                let players = seat(seats)?;
                self.play(id, game_id, seats, players).await?;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    fn balances(&self) -> Result<Vec<(String, u64)>> {
        block_in_place(|| {
            self.players
                .iter()
                .map(|p| Ok((p.pubkey().to_string(), self.rpc.get_balance(&p.pubkey())?)))
                .collect()
        })
    }

    /// Waits for the payout and checks every player got exactly their place's share.
    async fn check_prizes(
        &self,
        id: u64,
        before: &[(String, u64)],
        shares: [u64; 3],
    ) -> Result<()> {
        // Every game is analysed by Stockfish first; nothing is paid before.
        let t = self
            .wait_until(id, "the prizes", Duration::from_secs(1200), |t| {
                t.prizes_distributed
            })
            .await?;
        let ledger = block_in_place(|| fetch_prize_ledger(&self.rpc, &self.program, id))
            .map_err(|e| anyhow!(e))?;
        ensure!(
            ledger.status == TOURNAMENT_STATUS_COMPLETED,
            "on-chain status {}",
            ledger.status
        );
        ensure!(
            ledger.unpaid_wallets().is_empty(),
            "the chain still owes a prize"
        );
        let places = [&t.winner, &t.second_place, &t.third_place];
        let on_chain: Vec<Option<String>> = ledger.places[..3]
            .iter()
            .map(|p| p.map(|p| p.to_string()))
            .collect();
        for (place, (stored, chain)) in places.iter().zip(&on_chain).enumerate() {
            ensure!(
                *stored == chain,
                "place {}: store {stored:?}, chain {chain:?}",
                place + 1
            );
        }
        for ((wallet, before), (_, after)) in before.iter().zip(self.balances()?) {
            let place = places.iter().position(|p| p.as_ref() == Some(wallet));
            let expected = place.map_or(0, |p| PRIZE * shares[p] / 10_000);
            let got = after.saturating_sub(*before);
            println!(
                "  {}: place {:?}, prize {got} lamports",
                &wallet[..6],
                place.map(|p| p + 1)
            );
            ensure!(
                after >= *before && got == expected,
                "{wallet} should win {expected}, balance went {before} -> {after}"
            );
        }
        Ok(())
    }

    /// Creates a free two-seat tournament with a sponsored USDC prize, as the admin
    /// panel does, and checks registration stays closed until it is funded.
    async fn create_usdc(&self, name: &str, usdc: &TestUsdc, mut extra: Value) -> Result<u64> {
        let body = extra.as_object_mut().context("extra must be an object")?;
        body.insert("name".into(), json!(name));
        body.insert("max_players".into(), json!(2));
        body.insert("format".into(), json!("SingleElimination"));
        body.insert("entry_fee_lamports".into(), json!(0));
        body.insert("platform_fee_lamports".into(), json!(0));
        body.insert("usdc_mint".into(), json!(usdc.mint.to_string()));
        body.insert(
            "usdc_sponsor".into(),
            json!(usdc.sponsor.pubkey().to_string()),
        );
        body.insert("usdc_prize".into(), json!("500"));
        let reply = self.admin("/admin/tournament/create", &extra).await?;
        let id = reply["tournament_id"].as_u64().context("no id in reply")?;
        println!("{name}: created tournament {id}");
        ensure!(
            reply["usdc_prize"]["amount"] == json!("500"),
            "create reply: {reply}"
        );

        let player = &self.players[0];
        let uri = format!(
            "/tournament/{id}/build-register-tx?player={}&elo=1200",
            player.pubkey()
        );
        let (_, closed) = self.as_player(player, "GET", &uri, &json!({})).await?;
        ensure!(
            closed["prize_unfunded"] == json!(true),
            "registration before funding: {closed}"
        );
        println!("  registration waits for the prize");
        Ok(id)
    }

    /// The sponsor funds the prize through the Action; anyone else is refused.
    async fn fund_usdc(&self, id: u64, usdc: &TestUsdc) -> Result<()> {
        let action = format!("/api/actions/tournament/{id}/fund-prize");
        let (status, metadata) = self.app.get(&action).await?;
        ensure!(status == StatusCode::OK, "fund action: {status} {metadata}");
        ensure!(
            metadata["label"] == json!("Fund 500 USDC"),
            "fund action: {metadata}"
        );

        let stranger = self.players[1].pubkey().to_string();
        let (status, _) = self
            .app
            .post_json(&action, &json!({ "account": stranger }))
            .await?;
        ensure!(
            status == StatusCode::CONFLICT,
            "a non-sponsor got a funding transaction ({status})"
        );

        let sponsor = &usdc.sponsor;
        let had = block_in_place(|| usdc.balance(&self.rpc, &sponsor.pubkey()));
        let (status, reply) = self
            .app
            .post_json(&action, &json!({ "account": sponsor.pubkey().to_string() }))
            .await?;
        ensure!(
            status == StatusCode::OK,
            "fund transaction: {status} {reply}"
        );
        let bytes = BASE64.decode(reply["transaction"].as_str().context("no transaction")?)?;
        let mut tx: Transaction = bincode::deserialize(&bytes)?;
        tx.try_sign(&[sponsor], tx.message.recent_blockhash)?;
        block_in_place(|| solana::submit_signed_tx(&self.rpc, &bincode::serialize(&tx)?))
            .context("send the sponsor's transfer")?;

        let (_, view) = self.app.get(&format!("/api/tournament/{id}")).await?;
        ensure!(
            view["usdc_prize"]["funded"] == json!(true)
                && view["usdc_prize"]["funded_amount"] == json!("500"),
            "after funding: {}",
            view["usdc_prize"]
        );
        let left = block_in_place(|| usdc.balance(&self.rpc, &sponsor.pubkey()));
        ensure!(
            left + USDC_PRIZE == had,
            "sponsor balance went {had} -> {left}"
        );
        println!("  sponsor funded 500 USDC");
        Ok(())
    }

    /// A cancelled USDC tournament sends the prize back to the sponsor, not the backend.
    async fn usdc_cancelled(&self, usdc: &TestUsdc) -> Result<()> {
        let id = self
            .create_usdc("Live USDC cancelled", usdc, json!({}))
            .await?;
        self.fund_usdc(id, usdc).await?;
        self.register(id, &self.players[0]).await?;
        let before = block_in_place(|| usdc.balance(&self.rpc, &usdc.sponsor.pubkey()));
        let end = Instant::now() + Duration::from_secs(120);
        loop {
            let reply = self
                .admin(&format!("/admin/tournament/{id}/cancel"), &json!({}))
                .await?;
            match reply["status"].as_str() {
                Some("resolved") => break,
                Some("failed" | "needs_admin_review") => bail!("cancel: {reply}"),
                _ if Instant::now() > end => bail!("cancel never resolved: {reply}"),
                _ => tokio::time::sleep(Duration::from_secs(3)).await,
            }
        }
        let after = block_in_place(|| usdc.balance(&self.rpc, &usdc.sponsor.pubkey()));
        println!(
            "  cancelled, {} USDC units back to the sponsor",
            after.saturating_sub(before)
        );
        ensure!(
            after == before + USDC_PRIZE,
            "sponsor refund: balance went {before} -> {after}"
        );
        Ok(())
    }

    /// A two-player final with a SOL and a USDC prize split 60/30/10: both
    /// players are paid automatically, and the unawarded 10% of the USDC goes
    /// back to the sponsor once the tournament is closed.
    async fn usdc_final(&self, usdc: &TestUsdc) -> Result<()> {
        let shares = [6_000u16, 3_000, 1_000, 0, 0, 0, 0, 0, 0, 0];
        let id = self
            .create_usdc("Live USDC final", usdc, json!({ "prize_shares": shares }))
            .await?;
        self.admin(
            &format!("/admin/tournament/{id}/fund-prize"),
            &json!({ "amount_lamports": PRIZE }),
        )
        .await?;
        println!("  SOL prize locked");
        self.fund_usdc(id, usdc).await?;
        let pair = [&self.players[0], &self.players[1]];
        for player in pair {
            self.register(id, player).await?;
        }
        self.wait_until(id, "the start", Duration::from_secs(90), |t| {
            t.status == TournamentStatus::Active
        })
        .await?;
        println!("  started");
        let sol_before = self.balances()?;
        let sponsor_before = block_in_place(|| usdc.balance(&self.rpc, &usdc.sponsor.pubkey()));
        let games = self.play_out(id, lineup([Script::WhiteMates])).await?;
        ensure!(games == 1, "expected one final, played {games}");
        // Seven half-moves: cut too short to judge, so a person looks first.
        self.expect_held(id, "ended_early").await?;
        self.bypasses_are_refused(id, Some(&usdc.mint))?;
        self.approve(id).await?;

        self.wait_until(id, "the prizes", Duration::from_secs(420), |t| {
            t.prizes_distributed
        })
        .await?;
        let ledger = block_in_place(|| fetch_prize_ledger(&self.rpc, &self.program, id))
            .map_err(|e| anyhow!(e))?;
        ensure!(
            ledger.status == TOURNAMENT_STATUS_CLOSED,
            "on-chain status {} (expected closed once the remainder went back)",
            ledger.status
        );
        ensure!(
            ledger.unpaid_wallets().is_empty(),
            "the chain still owes a prize"
        );
        let sol_after = self.balances()?;
        for (place, share) in shares.iter().take(2).enumerate() {
            let wallet = ledger.places[place].context("a placed wallet is missing")?;
            let index = self
                .players
                .iter()
                .position(|p| p.pubkey() == wallet)
                .context("a place went to an unknown wallet")?;
            let usdc_got = block_in_place(|| usdc.balance(&self.rpc, &wallet));
            let sol_got = sol_after[index].1.saturating_sub(sol_before[index].1);
            println!(
                "  place {}: {usdc_got} USDC units, {sol_got} lamports",
                place + 1
            );
            ensure!(
                usdc_got == USDC_PRIZE * u64::from(*share) / 10_000,
                "place {} USDC: {usdc_got}",
                place + 1
            );
            ensure!(
                sol_got == PRIZE * u64::from(*share) / 10_000,
                "place {} SOL: {sol_got}",
                place + 1
            );
        }
        let sponsor_after = block_in_place(|| usdc.balance(&self.rpc, &usdc.sponsor.pubkey()));
        ensure!(
            sponsor_after == sponsor_before + USDC_PRIZE / 10,
            "the unawarded 10% should go back: sponsor {sponsor_before} -> {sponsor_after}"
        );
        println!("  unawarded 50 USDC back to the sponsor");
        Ok(())
    }

    /// Full bracket with entry fees: two semi-finals, one drawn and replayed, a final.
    /// The event is played but its prizes are held: players see "Results under review",
    /// the admin list says why, and the event is not finished on chain.
    async fn expect_held(&self, id: u64, reason: &str) -> Result<()> {
        self.wait_until(id, "the hold", Duration::from_secs(900), |t| {
            t.status == TournamentStatus::Completed && t.prize_hold_since.is_some()
        })
        .await?;
        let (_, view) = self.app.get(&format!("/api/tournament/{id}")).await?;
        ensure!(
            view["results_under_review"] == json!(true),
            "players should see results under review: {view}"
        );
        ensure!(
            view.get("prize_hold_kept").is_none() && view.get("prize_hold_since").is_none(),
            "players must not see why: {view}"
        );
        let (status, held) = self
            .app
            .admin_request("GET", "/admin/tournament/held", None)
            .await?;
        ensure!(status == StatusCode::OK, "held list: {status} {held}");
        let event = held["events"]
            .as_array()
            .and_then(|events| events.iter().find(|e| e["tournament_id"] == json!(id)))
            .context("the held event is missing from the admin list")?;
        ensure!(
            event["reasons"]
                .as_array()
                .is_some_and(|r| r.iter().any(|r| r["reason"] == json!(reason))),
            "expected a {reason} hold: {event}"
        );
        // A failed request reads as a missing account, so try a few times.
        let mut ledger = Err(String::new());
        for _ in 0..4 {
            ledger = block_in_place(|| fetch_prize_ledger(&self.rpc, &self.program, id));
            if ledger.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let ledger = ledger.map_err(|e| anyhow!(e))?;
        ensure!(
            ledger.status != TOURNAMENT_STATUS_COMPLETED,
            "a held event must not be finished on chain"
        );
        ensure!(
            !self.record(id).await?.prizes_distributed,
            "a held event was paid"
        );
        println!("  held ({reason}); players see \"Results under review\"");
        Ok(())
    }

    /// E1 to E3: while an event is held, nobody can take a prize straight from the
    /// program, neither the winner by claiming nor anyone by pushing the payout.
    fn bypasses_are_refused(&self, id: u64, usdc_mint: Option<&Pubkey>) -> Result<()> {
        let refused = |what: &str, result: Result<Signature>| -> Result<()> {
            match result {
                Ok(sig) => bail!("{what} went through while held: {sig}"),
                Err(e) => {
                    let e = format!("{e:#}");
                    ensure!(
                        e.contains("custom program error") || e.contains("Custom("),
                        "{what} failed for a reason other than the program refusing: {e}"
                    );
                    Ok(())
                }
            }
        };
        block_in_place(|| -> Result<()> {
            let winners: Vec<Pubkey> = self.players.iter().map(Signer::pubkey).collect();
            for player in &self.players {
                let claim = solana::claim_prize_ix(&self.program, id, &player.pubkey(), usdc_mint);
                refused("E1 claim", send_as_wallet(&self.rpc, player, &[], &[claim]))?;
            }
            let push = solana::distribute_tournament_prizes_ix(
                &self.program,
                id,
                &self.funder.pubkey(),
                &winners,
            );
            refused(
                "E2 SOL payout",
                send_as_wallet(&self.rpc, &self.funder, &[], &[push]),
            )?;
            if let Some(mint) = usdc_mint {
                let push = solana::usdc_prize::distribute_usdc_prizes_ix(
                    &self.program,
                    id,
                    &self.funder.pubkey(),
                    mint,
                    &winners,
                );
                refused(
                    "E3 USDC payout",
                    send_as_wallet(&self.rpc, &self.funder, &[], &[push]),
                )?;
            }
            Ok(())
        })?;
        println!("  claims and payouts straight to the program were refused");
        Ok(())
    }

    async fn approve(&self, id: u64) -> Result<()> {
        self.admin(
            &format!("/admin/tournament/{id}/approve-prize-release"),
            &json!({ "note": "live test: pay as played" }),
        )
        .await?;
        println!("  approved");
        Ok(())
    }

    /// Stands in for the detector flagging one side of a game.
    async fn flag(&self, game_id: u64) -> Result<()> {
        sqlx::query(
            "INSERT INTO anticheat_verdicts
             (game_id, engine_version, white_pubkey, black_pubkey, white_verdict,
              black_verdict, white_score, black_score, white_signals, black_signals)
             VALUES (?, 'live-test-flag', 'flagged-by-the-live-test', '', 'Flag', 'Clean',
                     1, 0, '{}', '{}')",
        )
        .bind(game_id.to_string())
        .execute(&self.app.state.store.pool())
        .await?;
        Ok(())
    }

    /// Waits until the admin list gives `reason` for holding the event.
    async fn wait_for_reason(&self, id: u64, reason: &str, timeout: Duration) -> Result<Value> {
        let end = Instant::now() + timeout;
        loop {
            let (status, held) = self
                .app
                .admin_request("GET", "/admin/tournament/held", None)
                .await?;
            ensure!(status == StatusCode::OK, "held list: {status} {held}");
            let found = held["events"].as_array().and_then(|events| {
                events
                    .iter()
                    .filter(|e| e["tournament_id"] == json!(id))
                    .flat_map(|e| e["reasons"].as_array().cloned().unwrap_or_default())
                    .find(|r| r["reason"] == json!(reason))
            });
            if let Some(found) = found {
                return Ok(found);
            }
            ensure!(
                Instant::now() < end,
                "tournament {id} was never held as {reason}: {held}"
            );
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    }

    /// A two-player final in which one seat is a cheating program and the other an honest
    /// one, from XFCHESS_LIVE_CHEATER and XFCHESS_LIVE_HONEST: commands that speak the
    /// protocol in `live/players.rs`. The server sees the moves as they are played and
    /// analyses the game; the prize must be held with the cheater named and the honest
    /// player not. It is then paid as played, which returns the test funds.
    async fn cheat(&self, cheater_cmd: &str, honest_cmd: &str) -> Result<()> {
        let id = self
            .create(
                "Live cheat",
                json!({ "format": "SingleElimination", "entry_fee_lamports": 0, "max_players": 2 }),
            )
            .await?;
        let (cheater, honest) = (&self.players[0], &self.players[1]);
        for player in [cheater, honest] {
            self.register(id, player).await?;
        }
        self.wait_until(id, "the start", Duration::from_secs(90), |t| {
            t.status == TournamentStatus::Active
        })
        .await?;
        println!("  started");
        let before = self.balances()?;
        let games = self
            .play_out(id, |seats| {
                let seat = |wallet: &Keypair| -> Result<Box<dyn Player>> {
                    Ok(if wallet.pubkey() == cheater.pubkey() {
                        Box::new(players::Program::spawn("cheater", cheater_cmd)?)
                    } else {
                        Box::new(players::Program::spawn("honest", honest_cmd)?)
                    })
                };
                Ok([seat(seats[0])?, seat(seats[1])?])
            })
            .await?;
        ensure!(games == 1, "expected one final, played {games}");
        let flagged = self
            .wait_for_reason(id, "flagged", Duration::from_secs(1800))
            .await?;
        let wallets = flagged["wallets"].as_array().cloned().unwrap_or_default();
        ensure!(
            wallets.contains(&json!(cheater.pubkey().to_string())),
            "the cheater was not named: {flagged}"
        );
        ensure!(
            !wallets.contains(&json!(honest.pubkey().to_string())),
            "the honest player was flagged: {flagged}"
        );
        self.expect_held(id, "flagged").await?;
        self.bypasses_are_refused(id, None)?;
        self.approve(id).await?;
        let t = self
            .wait_until(id, "the prizes", Duration::from_secs(600), |t| {
                t.prizes_distributed
            })
            .await?;
        for ((wallet, before), (_, after)) in before.iter().zip(self.balances()?) {
            let place = [&t.winner, &t.second_place]
                .iter()
                .position(|p| p.as_ref() == Some(wallet));
            println!(
                "  {}: place {:?}, received {} lamports",
                &wallet[..6],
                place.map(|p| p + 1),
                after.saturating_sub(*before)
            );
        }
        Ok(())
    }

    /// An open event of brand-new wallets, played with games long enough to be
    /// analysed: it pays from sign-up to payout without anyone deciding anything.
    async fn bracket(&self) -> Result<()> {
        let id = self
            .create(
                "Live bracket",
                json!({ "format": "SingleElimination", "entry_fee_lamports": ENTRY_FEE }),
            )
            .await?;
        for player in &self.players {
            self.register(id, player).await?;
        }
        // The fourth registration fills it, which starts it.
        self.wait_until(id, "the start", Duration::from_secs(90), |t| {
            t.status == TournamentStatus::Active
        })
        .await?;
        println!("  started");
        let before = self.balances()?;
        let games = self
            .play_out(
                id,
                lineup([
                    Script::LongWhiteMates,
                    Script::LongAgreedDraw,
                    Script::LongBlackMates,
                    Script::LongWhiteMates,
                ]),
            )
            .await?;
        ensure!(
            games == 4,
            "expected 2 semi-finals, a replay and a final, played {games}"
        );
        self.check_prizes(id, &before, [6_000, 3_000, 1_000]).await
    }

    /// Free Swiss event with an odd field, so every round has a bye. One game is
    /// flagged: the event stays unpaid, "Keep holding" keeps it so, and only an
    /// approval pays it as played.
    async fn swiss(&self) -> Result<()> {
        let id = self
            .create(
                "Live Swiss",
                json!({
                    "format": "Swiss", "swiss_rounds": 2, "min_players": 3,
                    "entry_fee_lamports": 0,
                }),
            )
            .await?;
        for player in &self.players[..3] {
            self.register(id, player).await?;
        }
        self.admin(&format!("/admin/tournament/{id}/start"), &json!({}))
            .await?;
        self.wait_until(id, "the start", Duration::from_secs(90), |t| {
            t.status == TournamentStatus::Active
        })
        .await?;
        println!("  started");
        let before = self.balances()?;
        let first = TournamentStore::swiss_game_id(id, 1, 1).context("game id")?;
        self.flag(first).await?;
        let games = self
            .play_out(id, lineup([Script::LongWhiteMates, Script::LongAgreedDraw]))
            .await?;
        ensure!(games == 2, "expected one game a round, played {games}");
        self.expect_held(id, "flagged").await?;
        self.bypasses_are_refused(id, None)?;
        self.admin(
            &format!("/admin/tournament/{id}/keep-holding"),
            &json!({ "note": "live test: looking at it" }),
        )
        .await?;
        tokio::time::sleep(Duration::from_secs(70)).await;
        self.expect_held(id, "kept_by_admin").await?;
        self.approve(id).await?;
        self.check_prizes(id, &before, [6_000, 3_000, 1_000]).await
    }

    /// Phase 6 from hold to appeal: a flagged Swiss event is held, the admin removes a
    /// player from its prizes with the review key, the player sees the decision and
    /// appeals, the admin reads the case file and decides the appeal, the player sees
    /// that, and the approved event pays the others with the places closed up.
    async fn appeal(&self) -> Result<()> {
        let id = self
            .create(
                "Live appeal",
                json!({
                    "format": "Swiss", "swiss_rounds": 2, "min_players": 3,
                    "entry_fee_lamports": 0,
                }),
            )
            .await?;
        for player in &self.players[..3] {
            self.register(id, player).await?;
        }
        self.admin(&format!("/admin/tournament/{id}/start"), &json!({}))
            .await?;
        self.wait_until(id, "the start", Duration::from_secs(90), |t| {
            t.status == TournamentStatus::Active
        })
        .await?;
        println!("  started");
        let before = self.balances()?;
        let first = TournamentStore::swiss_game_id(id, 1, 1).context("game id")?;
        self.flag(first).await?;
        let games = self
            .play_out(id, lineup([Script::LongWhiteMates, Script::LongAgreedDraw]))
            .await?;
        ensure!(games == 2, "expected one game a round, played {games}");
        self.expect_held(id, "flagged").await?;

        let removed = &self.players[0];
        let wallet = removed.pubkey().to_string();
        let subject = format!("event:{id}");
        let reply = self
            .admin(
                &format!("/admin/tournament/{id}/remove-from-prizes"),
                &json!({
                    "wallet": wallet,
                    "note": "live test: engine moves",
                    "admin_token": "test-admin-token",
                }),
            )
            .await?;
        println!(
            "  removed {} from the prizes: {}",
            &wallet[..6],
            reply["signature"]
        );

        let review = |reviews: &Value| -> Option<Value> {
            reviews["reviews"]
                .as_array()?
                .iter()
                .find(|r| r["subject"] == json!(subject))
                .cloned()
        };
        let (status, reviews) = self
            .as_player(removed, "GET", "/fair-play/reviews", &json!({}))
            .await?;
        ensure!(status == StatusCode::OK, "reviews: {status} {reviews}");
        let seen = review(&reviews).with_context(|| format!("no review shown: {reviews}"))?;
        ensure!(
            seen["status"] == json!("decided") && seen["can_appeal"] == json!(true),
            "the removal is not shown as a decision to appeal: {seen}"
        );
        println!("  the player sees: {}", seen["outcome"]);

        let (status, reply) = self
            .as_player(
                removed,
                "POST",
                "/fair-play/appeal",
                &json!({ "subject": subject, "text": "Live test: I played these games myself." }),
            )
            .await?;
        ensure!(status.is_success(), "appeal: {status} {reply}");
        let (status, again) = self
            .as_player(
                removed,
                "POST",
                "/fair-play/appeal",
                &json!({ "subject": subject, "text": "And again." }),
            )
            .await?;
        ensure!(!status.is_success(), "a second appeal was taken: {again}");
        println!("  appealed");

        let (status, file) = self
            .app
            .admin_request(
                "GET",
                &format!("/admin/anti-cheat/case-file?subject={subject}"),
                None,
            )
            .await?;
        ensure!(status == StatusCode::OK, "case file: {status} {file}");
        ensure!(
            file["removed"]
                .as_array()
                .is_some_and(|r| r.contains(&json!(wallet))),
            "the case file does not name the removed player: {file}"
        );
        let (status, open) = self
            .app
            .admin_request("GET", "/admin/anti-cheat/appeals?open=true", None)
            .await?;
        ensure!(status == StatusCode::OK, "appeals: {status} {open}");
        let appeal_id = open["appeals"]
            .as_array()
            .and_then(|a| a.iter().find(|a| a["subject"] == json!(subject)))
            .and_then(|a| a["id"].as_i64())
            .with_context(|| format!("the appeal is not listed: {open}"))?;
        self.admin(
            &format!("/admin/anti-cheat/appeals/{appeal_id}/decide"),
            &json!({ "decision": "decision_stands", "note": "live test: the moves match an engine" }),
        )
        .await?;
        let (_, reviews) = self
            .as_player(removed, "GET", "/fair-play/reviews", &json!({}))
            .await?;
        let seen = review(&reviews).with_context(|| format!("review gone: {reviews}"))?;
        ensure!(
            seen["outcome"] == json!("Your appeal was read: the decision stands."),
            "the player was not told the appeal decision: {seen}"
        );
        println!("  the appeal was decided and the player told");

        self.approve(id).await?;
        let t = self
            .wait_until(id, "the prizes", Duration::from_secs(1200), |t| {
                t.prizes_distributed
            })
            .await?;
        let places = [&t.winner, &t.second_place, &t.third_place];
        ensure!(
            !places.iter().any(|p| p.as_deref() == Some(wallet.as_str())),
            "the removed player still has a place: {places:?}"
        );
        let mut paid = 0;
        for ((who, before), (_, after)) in before.iter().zip(self.balances()?) {
            let got = after.saturating_sub(*before);
            println!("  {}: received {got} lamports", &who[..6]);
            if *who == wallet {
                ensure!(got == 0, "the removed player was paid {got}");
            }
            paid += got;
        }
        // The two who are left share the whole prize, less a lamport of rounding each.
        ensure!(
            paid + 3 >= PRIZE && paid <= PRIZE,
            "paid {paid} of a {PRIZE} prize"
        );
        Ok(())
    }

    /// Cancels `id` through the admin route, retrying until the refunds have gone out.
    async fn cancel(&self, id: u64) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(120);
        loop {
            let reply = self
                .admin(&format!("/admin/tournament/{id}/cancel"), &json!({}))
                .await?;
            match reply["status"].as_str() {
                Some("resolved") => return Ok(()),
                Some("failed" | "needs_admin_review") => bail!("cancel: {reply}"),
                _ if Instant::now() > end => bail!("cancel never resolved: {reply}"),
                _ => tokio::time::sleep(Duration::from_secs(3)).await,
            }
        }
    }

    /// Sign-ups through the Join Blink, as a wallet on another site makes them. One
    /// wallet follows the callback; the other never calls back, so the server must
    /// find it on the chain. Someone else's transaction admits nobody, and the
    /// cancel that follows only goes through because the server's roster matches.
    async fn blink(&self) -> Result<()> {
        let id = self
            .create(
                "Live blink",
                json!({ "format": "SingleElimination", "entry_fee_lamports": ENTRY_FEE }),
            )
            .await?;
        let (status, card) = self
            .app
            .get(&format!("/api/actions/tournament/{id}"))
            .await?;
        ensure!(status == StatusCode::OK, "join card: {status} {card}");
        ensure!(
            card["label"] == json!("Pay 0.001 SOL and register"),
            "join card: {card}"
        );
        let register = card["links"]["actions"][0]["href"]
            .as_str()
            .context("the card has no button")?
            .to_string();

        let [called_back, silent, outsider] = [0, 1, 2].map(|i| &self.players[i]);
        let mut sent = Vec::new();
        for player in [called_back, silent] {
            let account = json!({ "account": player.pubkey().to_string() });
            let (status, reply) = self.app.post_json(&register, &account).await?;
            ensure!(
                status == StatusCode::OK,
                "register action: {status} {reply}"
            );
            let bytes = BASE64.decode(reply["transaction"].as_str().context("no transaction")?)?;
            let mut tx: Transaction = bincode::deserialize(&bytes)?;
            tx.try_sign(&[player], tx.message.recent_blockhash)?;
            let signature =
                block_in_place(|| solana::submit_signed_tx(&self.rpc, &bincode::serialize(&tx)?))
                    .context("send the Blink registration")?;
            sent.push((reply, signature));
        }
        let before = block_in_place(|| -> Result<Vec<u64>> {
            Ok(vec![
                self.rpc.get_balance(&called_back.pubkey())?,
                self.rpc.get_balance(&silent.pubkey())?,
            ])
        })?;

        let callback = sent[0].0["links"]["next"]["href"]
            .as_str()
            .context("the registration has no callback")?
            .to_string();
        let forged = json!({
            "account": outsider.pubkey().to_string(),
            "signature": sent[1].1.to_string(),
        });
        let (status, reply) = self.app.post_json(&callback, &forged).await?;
        ensure!(
            status == StatusCode::UNPROCESSABLE_ENTITY,
            "another wallet's transaction was accepted: {status} {reply}"
        );

        let own = json!({
            "account": called_back.pubkey().to_string(),
            "signature": sent[0].1.to_string(),
        });
        let (status, done) = self.app.post_json(&callback, &own).await?;
        ensure!(
            status == StatusCode::OK && done["type"] == json!("completed"),
            "callback: {status} {done}"
        );
        let roster = self.record(id).await?.players;
        ensure!(
            roster == vec![called_back.pubkey().to_string()],
            "after the callback: {roster:?}"
        );
        println!("  the callback added its wallet; a forged one was refused");

        let silent_wallet = silent.pubkey().to_string();
        let synced = self
            .wait_until(id, "the roster sync", Duration::from_secs(90), |t| {
                t.players.contains(&silent_wallet)
            })
            .await?;
        ensure!(
            synced.players.len() == 2,
            "after the sync: {:?}",
            synced.players
        );
        println!("  the wallet that never called back was read from the chain");

        self.cancel(id).await?;
        let after = block_in_place(|| -> Result<Vec<u64>> {
            Ok(vec![
                self.rpc.get_balance(&called_back.pubkey())?,
                self.rpc.get_balance(&silent.pubkey())?,
            ])
        })?;
        ensure!(
            after == before.iter().map(|had| had + ENTRY_FEE).collect::<Vec<_>>(),
            "refunds: {before:?} -> {after:?}"
        );
        println!("  cancelled, both Blink entrants refunded");
        Ok(())
    }

    /// Cancelling gives a registered player the whole entry fee back.
    async fn cancelled(&self) -> Result<()> {
        let id = self
            .create(
                "Live cancelled",
                json!({ "format": "SingleElimination", "entry_fee_lamports": ENTRY_FEE }),
            )
            .await?;
        let player = &self.players[0];
        self.register(id, player).await?;
        let before = block_in_place(|| self.rpc.get_balance(&player.pubkey()))?;
        self.cancel(id).await?;
        let after = block_in_place(|| self.rpc.get_balance(&player.pubkey()))?;
        println!(
            "  cancelled, {} lamports refunded",
            after.saturating_sub(before)
        );
        ensure!(
            after == before + ENTRY_FEE,
            "refund: balance went {before} -> {after}"
        );
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live devnet: needs ~1 SOL and the tournament authority key; see the module doc"]
async fn bracket_swiss_and_cancelled_tournaments_run_to_the_payout() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "backend=info,warn".to_string()),
        )
        .with_writer(backend::telemetry::logging::RedactingStdout)
        .try_init();

    // The USDC scenario's 500-unit prize would make a large event, which waits 48 hours
    // for player reports; the approval path is the same, so the test skips the wait.
    std::env::set_var("PRIZE_AUTO_RELEASE_THRESHOLD_USDC_UNITS", "1000000000000");
    let authority = live::keypair_from("XFCHESS_LIVE_TOURNAMENT_AUTHORITY")?;
    let config = SigningConfig {
        solana_rpc_url: solana::rpc_url_or_devnet(),
        er_rpc_url: "https://devnet-eu.magicblock.app/".into(),
        magic_router_rpc_url: "https://devnet-router.magicblock.app".into(),
        program_id: PROGRAM_ID.into(),
        // Both take a keypair file path, as they do in production.
        fee_payer_keys: vec![std::env::var("XFCHESS_LIVE_FUNDER")?],
        vps_authority_key: Some(std::env::var("XFCHESS_LIVE_TOURNAMENT_AUTHORITY")?),
        ..common::test_config()
    };
    let rpc = solana::make_rpc(&config.solana_rpc_url)?;
    let authority_had = block_in_place(|| rpc.get_balance(&authority.pubkey()))?;
    let live = Live {
        app: start_backend(config.clone()).await?,
        config,
        rpc,
        program: PROGRAM_ID.parse()?,
        funder: live::keypair_from("XFCHESS_LIVE_FUNDER")?,
        players: (0..4).map(|_| Keypair::new()).collect(),
    };

    let result = async {
        block_in_place(|| -> Result<()> {
            let fund: Vec<_> = live
                .players
                .iter()
                .map(|p| (p.pubkey(), PLAYER_FUNDS))
                .chain([(authority.pubkey(), AUTHORITY_FUNDS)])
                .map(|(to, lamports)| {
                    solana_system_interface::instruction::transfer(
                        &live.funder.pubkey(),
                        &to,
                        lamports,
                    )
                })
                .collect();
            solana::sign_and_submit(&live.rpc, &live.funder, &fund).context("fund wallets")?;
            let run = chrono::Utc::now().timestamp();
            for (i, player) in live.players.iter().enumerate() {
                let profile = client::init_profile_ix(
                    live.program,
                    player.pubkey(),
                    format!("t{i}{run}"),
                    "GB".to_string(),
                    631_152_000, // 1 January 1990
                )?;
                send_as_wallet(&live.rpc, player, &[], &[profile]).context("create profile")?;
            }
            Ok(())
        })?;
        // XFCHESS_LIVE_ONLY=bracket|swiss|appeal|cancelled|usdc|blink|cheat runs one of them.
        let only = std::env::var("XFCHESS_LIVE_ONLY").unwrap_or_default();
        let wanted = |name: &str| only.is_empty() || only == name;
        if wanted("usdc") {
            let usdc = block_in_place(|| TestUsdc::create(&live.rpc, &live.funder))?;
            let outcome = async {
                live.usdc_cancelled(&usdc).await.context("usdc cancelled")?;
                live.usdc_final(&usdc).await.context("usdc final")
            }
            .await;
            block_in_place(|| live::return_funds(&live.rpc, &usdc.sponsor, &live.funder.pubkey()));
            outcome?;
        }
        if wanted("cancelled") {
            live.cancelled().await.context("cancelled")?;
        }
        if wanted("blink") {
            live.blink().await.context("blink")?;
        }
        if wanted("bracket") {
            live.bracket().await.context("bracket")?;
        }
        if wanted("swiss") {
            live.swiss().await.context("swiss")?;
        }
        // Only with the review key, which signs the removal.
        match std::env::var("XFCHESS_LIVE_REVIEW") {
            Ok(review) if wanted("appeal") => {
                std::env::set_var("REVIEW_AUTHORITY_KEYPAIR", review);
                live.appeal().await.context("appeal")?;
            }
            _ if only == "appeal" => bail!("set XFCHESS_LIVE_REVIEW to run the appeal event"),
            _ => {}
        }
        // Only with the two programs named; the cheaters are private.
        let programs = (
            std::env::var("XFCHESS_LIVE_CHEATER"),
            std::env::var("XFCHESS_LIVE_HONEST"),
        );
        match programs {
            (Ok(cheater), Ok(honest)) if wanted("cheat") => {
                live.cheat(&cheater, &honest).await.context("cheat")?;
            }
            _ if only == "cheat" => {
                bail!("set XFCHESS_LIVE_CHEATER and XFCHESS_LIVE_HONEST to run the cheat event")
            }
            _ => {}
        }
        Ok(())
    }
    .await;

    block_in_place(|| {
        let to = live.funder.pubkey();
        for player in &live.players {
            live::return_funds(&live.rpc, player, &to);
        }
        if let Ok(now) = live.rpc.get_balance(&authority.pubkey()) {
            let left = now.saturating_sub(authority_had + 5_000);
            println!(
                "authority spent {} lamports",
                AUTHORITY_FUNDS.saturating_sub(left)
            );
            if left > 0 {
                let back =
                    solana_system_interface::instruction::transfer(&authority.pubkey(), &to, left);
                if let Err(e) = solana::sign_and_submit(&live.rpc, &authority, &[back]) {
                    println!(
                        "could not return the authority's funds: {}",
                        solana::redact_urls_in(&e.to_string())
                    );
                }
            }
        }
    });
    result
}
