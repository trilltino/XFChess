use anyhow::Result;
use serde::{Deserialize, Serialize};
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::{Keypair, Signer};

use crate::signing::elimination::chain::initialize_match_batches;
use crate::signing::solana;
use crate::signing::solana::tournament_account::{
    fetch_prize_ledger, PrizeLedger, TOURNAMENT_STATUS_COMPLETED, TOURNAMENT_STATUS_REGISTRATION,
};
use crate::signing::solana::usdc_prize::{
    associated_token_address, create_associated_token_account_idempotent_ix, fund_usdc_prize_ix,
};
use crate::signing::solana::{claim_prize_ix, register_player_ix, start_tournament_ix};

use crate::signing::storage::tournament::TournamentStore;
use crate::signing::wager_prices::{self, usdc_label, usdc_units, WagerPrices};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine};

/// The Solana Actions spec version these endpoints follow, sent as `X-Action-Version`.
pub const ACTION_VERSION: &str = "2.2";

/// CAIP-2 ids of the Solana clusters, for the `X-Blockchain-Ids` header.
const SOLANA_MAINNET_ID: &str = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp";
const SOLANA_DEVNET_ID: &str = "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1";
const SOLANA_TESTNET_ID: &str = "solana:4uhcVJyU9pJkvQyS88uRDiswHXSCkY3z";

/// The cluster these actions' transactions are for, so Blink clients send them to
/// the right network: `SOLANA_CLUSTER` when set, else read from the RPC URL.
pub fn solana_blockchain_id(rpc_url: &str) -> &'static str {
    cluster_id(std::env::var("SOLANA_CLUSTER").ok().as_deref(), rpc_url)
}

fn cluster_id(cluster: Option<&str>, rpc_url: &str) -> &'static str {
    match cluster.map(str::to_ascii_lowercase).as_deref() {
        Some("mainnet" | "mainnet-beta") => SOLANA_MAINNET_ID,
        Some("testnet") => SOLANA_TESTNET_ID,
        Some(_) => SOLANA_DEVNET_ID,
        None if rpc_url.contains("mainnet") => SOLANA_MAINNET_ID,
        None if rpc_url.contains("testnet") => SOLANA_TESTNET_ID,
        None => SOLANA_DEVNET_ID,
    }
}

/// The picture on every XFChess Blink card.
pub const BLINK_ICON: &str = "https://xfchess.com/og-image.png";

/// `ActionGetResponse`, and the `NextAction` a confirmed transaction leads to.
#[derive(Debug, Serialize)]
pub struct ActionMetadata {
    /// `"action"`, or `"completed"` for the end of a chain.
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub icon: String,
    pub title: String,
    pub description: String,
    pub label: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<ActionLinks>,
}

impl ActionMetadata {
    /// A card offering one transaction.
    pub fn offering(title: String, description: String, button: String, href: String) -> Self {
        Self {
            kind: "action",
            icon: BLINK_ICON.to_string(),
            title,
            description,
            label: button.clone(),
            disabled: false,
            links: Some(ActionLinks {
                actions: vec![Action::transaction(button, href)],
            }),
        }
    }

    /// A card whose button cannot be used, saying why on the button.
    pub fn unavailable(title: String, description: String, reason: &str) -> Self {
        Self {
            kind: "action",
            icon: BLINK_ICON.to_string(),
            title,
            description,
            label: reason.to_string(),
            disabled: true,
            links: None,
        }
    }

    /// The final card of a chain, shown once the transaction has landed.
    pub fn completed(title: String, description: String, label: &str) -> Self {
        Self {
            kind: "completed",
            icon: BLINK_ICON.to_string(),
            title,
            description,
            label: label.to_string(),
            disabled: false,
            links: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ActionLinks {
    pub actions: Vec<Action>,
}

/// A `LinkedAction` button.
#[derive(Debug, Serialize)]
pub struct Action {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub label: String,
    pub href: String,
}

impl Action {
    pub fn transaction(label: String, href: String) -> Self {
        Self {
            kind: "transaction",
            label,
            href,
        }
    }
}

#[derive(Deserialize)]
pub struct RegisterTransactionRequest {
    pub account: String,
}

/// `ActionPostResponse`: the transaction for the wallet to sign.
#[derive(Debug, Serialize)]
pub struct TransactionResponse {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub transaction: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<PostResponseLinks>,
    pub fee_estimate: u64,
}

impl TransactionResponse {
    pub fn new(transaction: String, fee_estimate: u64) -> Self {
        Self {
            kind: "transaction",
            transaction,
            message: None,
            links: None,
            fee_estimate,
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Asks the Blink client to POST `{account, signature}` to `href` once the
    /// transaction has confirmed, and to show the card that call returns.
    pub fn then_post(mut self, href: String) -> Self {
        self.links = Some(PostResponseLinks {
            next: NextActionLink { kind: "post", href },
        });
        self
    }
}

#[derive(Debug, Serialize)]
pub struct PostResponseLinks {
    pub next: NextActionLink,
}

#[derive(Debug, Serialize)]
pub struct NextActionLink {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub href: String,
}

#[derive(Serialize)]
pub struct ValidationResult {
    pub valid: bool,
    pub error: Option<String>,
    pub next_action: Option<String>,
}

#[derive(Serialize)]
pub struct BalanceResult {
    pub wallet: String,
    pub balance_lamports: u64,
    pub sufficient: bool,
    pub required_lamports: u64,
}

/// A tournament's whole prize as one USDC figure (its SOL pool converted, plus a
/// sponsor's USDC), or `None` when it offers no prize.
pub fn prize_label(
    tournament: &crate::signing::storage::tournament::TournamentRecord,
    prices: Option<&WagerPrices>,
) -> Option<String> {
    let sponsored = match tournament.usdc_mint {
        Some(_) => tournament.usdc_prize_units,
        None => 0,
    };
    (tournament.prize_pool > 0 || sponsored > 0).then(|| {
        usdc_label(
            usdc_units(tournament.prize_pool, prices)
                .and_then(|units| units.checked_add(sponsored)),
        )
    })
}

/// What a tournament's Join card says, from its stored record and, for a USDC
/// prize, whether the sponsor has funded it (`None` when the chain could not be read).
pub fn join_card(
    tournament: &crate::signing::storage::tournament::TournamentRecord,
    usdc_prize_funded: Option<bool>,
    prices: Option<&WagerPrices>,
) -> ActionMetadata {
    use crate::signing::storage::tournament::{TournamentFormat, TournamentStatus};

    let id = tournament.tournament_id;
    let format = match tournament.format() {
        TournamentFormat::SingleElimination => "knockout".to_string(),
        TournamentFormat::Swiss { rounds } => format!("{rounds}-round Swiss"),
    };
    let entry = match tournament.entry_fee_lamports {
        0 => "Free entry".to_string(),
        fee => format!("Entry {}", usdc_label(usdc_units(fee, prices))),
    };
    let prize = prize_label(tournament, prices)
        .map_or_else(String::new, |total| format!(" Prize {total}."));
    let description = format!(
        "{}-player {format} chess tournament on XFChess. {entry}.{prize} {}/{} registered.",
        tournament.max_players,
        tournament.players.len(),
        tournament.max_players
    );
    let title = tournament.name.clone();

    let closed = if tournament.status != TournamentStatus::Registration {
        Some("Registration closed")
    } else if tournament.is_full() {
        Some("Tournament full")
    } else if tournament.password_hash.is_some() {
        Some("Invite only: join in the XFChess app")
    } else if tournament.usdc_mint.is_some() && usdc_prize_funded == Some(false) {
        Some("Opens once the prize is funded")
    } else {
        None
    };
    if let Some(reason) = closed {
        return ActionMetadata::unavailable(title, description, reason);
    }
    let button = match tournament.entry_fee_lamports {
        0 => "Register for free".to_string(),
        fee => format!("Pay {} and register", usdc_label(usdc_units(fee, prices))),
    };
    ActionMetadata::offering(
        title,
        description,
        button,
        format!("/api/actions/tournament/{id}/register"),
    )
}

/// The sign-up transaction for `wallet`: the program's own `register_player`, with
/// the backend paying the network fee. Callers check the tournament is open first.
pub async fn build_register_transaction(
    tournament_id: u64,
    wallet_pubkey: &Pubkey,
    store: &TournamentStore,
    program_id: &Pubkey,
    fee_payer: &Keypair,
    host_treasury: &Pubkey,
) -> Result<TransactionResponse> {
    let tournament = store
        .get(tournament_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("Tournament {} not found", tournament_id))?;

    // The program reads the rating from the player's profile; the argument is unused.
    let instruction = register_player_ix(
        program_id,
        tournament_id,
        0,
        wallet_pubkey,
        tournament.max_players,
        host_treasury,
    );

    let rpc = solana::make_rpc(&solana::rpc_url_or_devnet())?;
    // The program refuses registrations until a sponsored prize is funded.
    if tournament.usdc_mint.is_some() {
        let ledger = fetch_prize_ledger(&rpc, program_id, tournament_id)
            .map_err(|e| anyhow::anyhow!("Could not read tournament {tournament_id}: {e}"))?;
        anyhow::ensure!(
            ledger.usdc_prize_funded,
            "Registration opens once the sponsor has funded the prize"
        );
    }
    // Wallet signing requires a finalized blockhash visible on the selected cluster.
    let blockhash = solana::wallet_signable_blockhash(&rpc)?;

    use solana_sdk::{message::Message, transaction::Transaction};
    let message = Message::new(&[instruction], Some(&fee_payer.pubkey()));
    let mut transaction = Transaction::new_unsigned(message);
    transaction.try_partial_sign(&[fee_payer], blockhash)?;

    let transaction_bytes = bincode::serialize(&transaction)?;
    let transaction_base64 = BASE64_STANDARD.encode(&transaction_bytes);

    let entry = match tournament.entry_fee_lamports {
        0 => "free entry".to_string(),
        fee => {
            let prices = wager_prices::current(&solana::rpc_url_or_devnet(), program_id).await;
            format!("{} entry fee", usdc_label(usdc_units(fee, prices.as_ref())))
        }
    };
    Ok(
        TransactionResponse::new(transaction_base64, tournament.entry_fee_lamports)
            .with_message(format!("Register for {} ({entry})", tournament.name))
            .then_post(format!(
                "/api/actions/tournament/{tournament_id}/register/confirm"
            )),
    )
}

/// Builds the claim for a placed wallet's unpaid prize, read from the chain:
/// its SOL share, plus its USDC share when the tournament has a funded USDC prize.
/// The prize crank normally pays winners automatically; this is the fallback.
pub async fn build_claim_prize_transaction(
    tournament_id: u64,
    claimant: &Pubkey,
    program_id: &Pubkey,
    fee_payer: &Keypair,
) -> Result<TransactionResponse> {
    let rpc = solana::make_rpc(&solana::rpc_url_or_devnet())?;
    let ledger = fetch_prize_ledger(&rpc, program_id, tournament_id)
        .map_err(|e| anyhow::anyhow!("Could not read tournament {tournament_id}: {e}"))?;
    anyhow::ensure!(
        ledger.status == TOURNAMENT_STATUS_COMPLETED,
        "Tournament {tournament_id} has not finished"
    );
    let place = ledger
        .places
        .iter()
        .position(|place| *place == Some(*claimant))
        .ok_or_else(|| {
            anyhow::anyhow!("Wallet {claimant} did not place in tournament {tournament_id}")
        })?;
    let share = ledger.prize_shares[place];
    anyhow::ensure!(share > 0, "Wallet {claimant} placed without a prize share");
    anyhow::ensure!(
        ledger.prizes_claimed & (1u16 << place) == 0,
        "Wallet {claimant} has already been paid"
    );

    let usdc_mint = ledger
        .usdc_prize_mint
        .filter(|_| ledger.has_funded_usdc_prize());
    let mut instructions = Vec::with_capacity(2);
    if let Some(mint) = usdc_mint {
        // The winner pays for their own token account, if they do not have one yet.
        instructions.push(create_associated_token_account_idempotent_ix(
            claimant, claimant, &mint,
        ));
    }
    instructions.push(claim_prize_ix(
        program_id,
        tournament_id,
        claimant,
        usdc_mint.as_ref(),
    ));

    // Wallet signing requires a finalized blockhash visible on the selected cluster.
    let blockhash = solana::wallet_signable_blockhash(&rpc)?;

    use solana_sdk::{message::Message, transaction::Transaction};
    let message = Message::new(&instructions, Some(&fee_payer.pubkey()));
    let mut transaction = Transaction::new_unsigned(message);
    transaction.try_partial_sign(&[fee_payer], blockhash)?;

    let transaction_bytes = bincode::serialize(&transaction)?;
    let transaction_base64 = BASE64_STANDARD.encode(&transaction_bytes);

    let prize_lamports = (u128::from(ledger.prize_pool) * u128::from(share) / 10_000) as u64;
    Ok(TransactionResponse::new(transaction_base64, prize_lamports)
        .with_message(format!("Claim your prize from tournament {tournament_id}")))
}

/// What a sponsor is asked to put up for a tournament's USDC prize.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsdcPrizeOffer {
    pub mint: Pubkey,
    pub sponsor: Pubkey,
    pub amount: u64,
}

/// Checks a tournament can take its USDC prize from `sponsor` right now.
pub fn usdc_prize_offer(
    ledger: &PrizeLedger,
    planned_amount: u64,
    sponsor: &Pubkey,
) -> Result<UsdcPrizeOffer> {
    let mint = ledger
        .usdc_prize_mint
        .ok_or_else(|| anyhow::anyhow!("This tournament has no USDC prize"))?;
    anyhow::ensure!(
        !ledger.usdc_prize_funded,
        "The USDC prize is already funded"
    );
    anyhow::ensure!(
        ledger.status == TOURNAMENT_STATUS_REGISTRATION && ledger.num_registered_players == 0,
        "The USDC prize can only be funded before anyone registers"
    );
    anyhow::ensure!(
        ledger.usdc_prize_sponsor == Some(*sponsor),
        "Wallet {sponsor} is not this tournament's prize sponsor"
    );
    anyhow::ensure!(
        planned_amount > 0,
        "No USDC prize amount was set for this tournament"
    );
    Ok(UsdcPrizeOffer {
        mint,
        sponsor: *sponsor,
        amount: planned_amount,
    })
}

/// Builds the sponsor's transfer of the planned USDC prize into the tournament's
/// escrow. The sponsor signs and pays the network fee; the backend does not sign.
pub async fn build_fund_usdc_prize_transaction(
    tournament_id: u64,
    sponsor: &Pubkey,
    planned_amount: u64,
    program_id: &Pubkey,
) -> Result<TransactionResponse> {
    let rpc = solana::make_rpc(&solana::rpc_url_or_devnet())?;
    let ledger = fetch_prize_ledger(&rpc, program_id, tournament_id)
        .map_err(|e| anyhow::anyhow!("Could not read tournament {tournament_id}: {e}"))?;
    let offer = usdc_prize_offer(&ledger, planned_amount, sponsor)?;

    let source = associated_token_address(sponsor, &offer.mint);
    let balance = rpc
        .get_token_account_balance(&source)
        .map_err(|_| anyhow::anyhow!("Wallet {sponsor} has no USDC account"))?;
    let held: u64 = balance.amount.parse().unwrap_or(0);
    anyhow::ensure!(
        held >= offer.amount,
        "Wallet {sponsor} holds {} but the prize is {}",
        // Rounded down, so a balance just short never reads as enough.
        usdc_label(Some(held - held % 10_000)),
        usdc_label(Some(offer.amount))
    );

    let instruction = fund_usdc_prize_ix(
        program_id,
        tournament_id,
        sponsor,
        &offer.mint,
        offer.amount,
    );
    let blockhash = solana::wallet_signable_blockhash(&rpc)?;

    use solana_sdk::{message::Message, transaction::Transaction};
    let mut message = Message::new(&[instruction], Some(sponsor));
    message.recent_blockhash = blockhash;
    let transaction = Transaction::new_unsigned(message);
    let transaction_bytes = bincode::serialize(&transaction)?;
    Ok(
        TransactionResponse::new(BASE64_STANDARD.encode(&transaction_bytes), 5000).with_message(
            format!(
                "Fund the {} prize of tournament {tournament_id}",
                usdc_label(Some(offer.amount))
            ),
        ),
    )
}

pub async fn build_start_tournament_transactions(
    tournament_id: u64,
    store: &TournamentStore,
    program_id: &Pubkey,
    authority: &Keypair,
    host_treasury: &Pubkey,
) -> Result<Vec<String>> {
    let tournament = store
        .get(tournament_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("Tournament {} not found", tournament_id))?;

    // Fetch one shared blockhash on the blocking pool for the batch.
    let bh = tokio::task::spawn_blocking(|| {
        solana::make_rpc(&solana::rpc_url_or_devnet())?.get_latest_blockhash()
    })
    .await??;
    // The bracket the store draws when the event starts (none for Swiss).
    let mut started = tournament.clone();
    started.start().map_err(anyhow::Error::msg)?;

    let start = start_tournament_ix(
        program_id,
        tournament_id,
        tournament.max_players,
        &authority.pubkey(),
        host_treasury,
    );
    let match_batches = started.elimination().map_or_else(Vec::new, |bracket| {
        initialize_match_batches(program_id, &authority.pubkey(), tournament_id, bracket)
    });

    // Tx 1 starts the event; the rest create the bracket's match accounts.
    use solana_sdk::{message::Message, transaction::Transaction};
    let mut out = Vec::with_capacity(1 + match_batches.len());
    for ixs in std::iter::once(vec![start]).chain(match_batches) {
        let msg = Message::new(&ixs, Some(&authority.pubkey()));
        let tx = Transaction::new(&[authority], msg, bh);
        out.push(BASE64_STANDARD.encode(bincode::serialize(&tx)?));
    }

    Ok(out)
}

pub async fn check_wallet_balance(
    wallet_pubkey: &Pubkey,
    tournament_id: u64,
    store: &TournamentStore,
) -> Result<BalanceResult> {
    let tournament = store
        .get(tournament_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("Tournament {} not found", tournament_id))?;

    // Synchronous client: read on the blocking pool so a slow endpoint cannot
    // pin an async worker for the client's full 30 s timeout.
    let wallet = *wallet_pubkey;
    let balance = tokio::task::spawn_blocking(move || {
        solana::make_rpc(&solana::rpc_url_or_devnet())?.get_balance(&wallet)
    })
    .await??;

    let required = tournament.entry_fee_lamports + 5000;
    let sufficient = balance >= required;

    Ok(BalanceResult {
        wallet: wallet_pubkey.to_string(),
        balance_lamports: balance,
        sufficient,
        required_lamports: required,
    })
}

pub async fn validate_registration(
    tournament_id: u64,
    wallet_pubkey: &Pubkey,
    store: &TournamentStore,
    elo_cache: &crate::signing::EloCache,
    _identity_vault: &crate::signing::IdentityVault,
    ip_address: Option<String>,
) -> Result<ValidationResult> {
    let tournament = store
        .get(tournament_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("Tournament {} not found", tournament_id))?;

    // Check tournament capacity
    if tournament.players.len() >= tournament.max_players as usize {
        return Ok(ValidationResult {
            valid: false,
            error: Some("Tournament is full".to_string()),
            next_action: None,
        });
    }

    // Check registration status
    if tournament.status != crate::signing::storage::tournament::TournamentStatus::Registration {
        return Ok(ValidationResult {
            valid: false,
            error: Some("Tournament is not in registration phase".to_string()),
            next_action: None,
        });
    }

    // Check if already registered
    if tournament
        .players
        .iter()
        .any(|p| p == &wallet_pubkey.to_string())
    {
        return Ok(ValidationResult {
            valid: false,
            error: Some("Already registered for this tournament".to_string()),
            next_action: None,
        });
    }

    // Convert PlayerProfile centiscale Elo to the display scale used by tournament bounds.
    let wallet_str = wallet_pubkey.to_string();
    let cached_elo = elo_cache.get_elo(&wallet_str).await;
    let player_elo = match cached_elo {
        Ok(cached) => (cached.elo_rating / 100.0).round() as u32,
        Err(_) => 1200,
    };

    // Check ELO range
    if let Some(elo_min) = tournament.elo_min {
        if player_elo < elo_min {
            return Ok(ValidationResult {
                valid: false,
                error: Some(format!("ELO too low. Minimum: {}", elo_min)),
                next_action: None,
            });
        }
    }

    if let Some(elo_max) = tournament.elo_max {
        if player_elo > elo_max {
            return Ok(ValidationResult {
                valid: false,
                error: Some(format!("ELO too high. Maximum: {}", elo_max)),
                next_action: None,
            });
        }
    }

    // IP-based pattern detection (if IP provided)
    if let Some(ip) = ip_address {
        if let Some(pattern_error) = super::anti_cheat::check_ip_patterns(&ip, tournament_id).await
        {
            return Ok(ValidationResult {
                valid: false,
                error: Some(pattern_error),
                next_action: None,
            });
        }
    }

    // All checks passed
    Ok(ValidationResult {
        valid: true,
        error: None,
        next_action: Some(format!(
            "/api/actions/tournament/{}/register",
            tournament_id
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing::storage::tournament::{TournamentRecord, TournamentStatus};

    fn open_event(entry_fee: u64) -> TournamentRecord {
        let mut t = TournamentRecord::new(42, "Friday Knockout", entry_fee);
        t.max_players = 8;
        t.players = vec!["A".into(), "B".into()];
        t
    }

    #[test]
    fn the_cluster_comes_from_the_setting_then_the_rpc_url() {
        assert_eq!(cluster_id(Some("mainnet-beta"), ""), SOLANA_MAINNET_ID);
        assert_eq!(
            cluster_id(Some("Devnet"), "https://x.mainnet.y"),
            SOLANA_DEVNET_ID
        );
        assert_eq!(
            cluster_id(None, "https://api.mainnet-beta.solana.com"),
            SOLANA_MAINNET_ID
        );
        assert_eq!(
            cluster_id(None, "https://api.devnet.solana.com"),
            SOLANA_DEVNET_ID
        );
        assert_eq!(
            cluster_id(None, "https://rpc.example/token"),
            SOLANA_DEVNET_ID
        );
    }

    #[test]
    fn a_free_open_event_offers_free_registration() -> anyhow::Result<()> {
        let card = serde_json::to_value(join_card(&open_event(0), None, None))?;
        assert_eq!(card["type"], "action");
        assert_eq!(card["icon"], BLINK_ICON);
        assert!(card.get("disabled").is_none());
        let button = &card["links"]["actions"][0];
        assert_eq!(button["type"], "transaction");
        assert_eq!(button["label"], "Register for free");
        assert_eq!(button["href"], "/api/actions/tournament/42/register");
        let description = card["description"].as_str().unwrap_or_default();
        assert!(description.contains("Free entry") && description.contains("2/8 registered"));
        Ok(())
    }

    #[test]
    fn a_paid_event_names_its_fee() -> anyhow::Result<()> {
        // $100 per SOL.
        let prices = WagerPrices {
            min_wager_usd_cents: 200,
            platform_fee_usd_cents: 25,
            min_wager_lamports: 20_000_000,
            platform_fee_lamports: 2_500_000,
            network_cost_lamports: 0,
        };
        let event = open_event(50_000_000);
        let card = serde_json::to_value(join_card(&event, None, Some(&prices)))?;
        assert_eq!(
            card["links"]["actions"][0]["label"],
            "Pay 5.00 USDC and register"
        );
        let card = serde_json::to_value(join_card(&event, None, None))?;
        assert_eq!(
            card["links"]["actions"][0]["label"],
            "Pay — USDC and register"
        );
        Ok(())
    }

    #[test]
    fn closed_events_disable_the_button_and_say_why() -> anyhow::Result<()> {
        let mut started = open_event(0);
        started.status = TournamentStatus::Active;
        let mut full = open_event(0);
        full.max_players = 2;
        let mut private = open_event(0);
        private.password_hash = Some("hash".into());
        let mut unfunded = open_event(0);
        unfunded.usdc_mint = Some("4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".into());
        unfunded.usdc_prize_units = 500_000_000;
        for (record, funded, reason) in [
            (started, None, "Registration closed"),
            (full, None, "Tournament full"),
            (private, None, "Invite only: join in the XFChess app"),
            (
                unfunded.clone(),
                Some(false),
                "Opens once the prize is funded",
            ),
        ] {
            let card = serde_json::to_value(join_card(&record, funded, None))?;
            assert_eq!(card["disabled"], true, "{reason}");
            assert_eq!(card["label"], reason);
            assert!(card.get("links").is_none(), "{reason}");
        }
        let card = serde_json::to_value(join_card(&unfunded, Some(true), None))?;
        assert!(card.get("disabled").is_none());
        assert!(card["description"]
            .as_str()
            .is_some_and(|d| d.contains("Prize 500.00 USDC")));
        Ok(())
    }

    #[test]
    fn a_registration_response_chains_to_the_confirmation_callback() -> anyhow::Result<()> {
        let response = serde_json::to_value(
            TransactionResponse::new("dHg=".into(), 0)
                .with_message("Register")
                .then_post("/api/actions/tournament/42/register/confirm".into()),
        )?;
        assert_eq!(response["type"], "transaction");
        assert_eq!(response["transaction"], "dHg=");
        assert_eq!(response["message"], "Register");
        assert_eq!(response["links"]["next"]["type"], "post");
        assert_eq!(
            response["links"]["next"]["href"],
            "/api/actions/tournament/42/register/confirm"
        );

        let done = serde_json::to_value(ActionMetadata::completed(
            "Friday Knockout".into(),
            "You're registered.".into(),
            "Registered",
        ))?;
        assert_eq!(done["type"], "completed");
        assert!(done.get("links").is_none());
        Ok(())
    }
}
