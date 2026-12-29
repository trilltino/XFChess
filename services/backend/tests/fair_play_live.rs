//! Opt-in live devnet run of the program's fair play rules for wagers: the wait before
//! a finished wager can be settled, the review key's hold and fast payment, and that
//! nobody can go around them straight to the program. Three wagered games between
//! throwaway wallets, played on the base layer:
//!
//! - A is held and decided against the result; the decision is paid, the review key
//!   gains nothing (E4, E7, E8, E9).
//! - B is checked clean and paid at once with the review key.
//! - C waits out the wait: a hold is then too late and anyone may settle it (E5, E6).
//!
//! For the run the wait is set to a few seconds; the settings are put back afterwards.
//!
//! Set XFCHESS_LIVE_FUNDER (a devnet keypair file with at least 0.2 SOL and
//! 8 test USDC, from https://faucet.circle.com),
//! XFCHESS_LIVE_REVIEW (the review key's file) and XFCHESS_LIVE_CONFIG_AUTHORITY (the
//! settings authority's file). Run
//! cargo test -p backend --test fair_play_live -- --ignored --nocapture.

mod live;

use anyhow::{bail, ensure, Context as _, Result};
use backend::signing::solana::{self, game_account, game_account::GameAccount};
use backend::signing::wager_hold::WagerWait;
use live::{send_as_wallet, PROGRAM_ID};
use solana_client::rpc_client::RpcClient;
use solana_sdk::{
    pubkey::Pubkey,
    signature::{Keypair, Signature, Signer},
};
use std::time::Duration;
use xfchess_client_solana::instructions as client;
use xfchess_game::errors::GameErrorCode;

/// 2 USDC, the smallest stake there is.
const WAGER: u64 = 2_000_000;
const WAIT_SECS: i64 = 20;
const PLAYER_FUNDS: u64 = 40_000_000;
const SESSION_FUNDS: u64 = 40_000_000;
const REVIEW_FLOOR: u64 = 20_000_000;
const STRANGER_FUNDS: u64 = 5_000_000;
const MATCH_TYPE_RATED: u8 = 1;

struct Live {
    base: RpcClient,
    program: Pubkey,
    funder: Keypair,
    review: Keypair,
    config_authority: Keypair,
    host: Keypair,
    joiner: Keypair,
    session: Keypair,
    stranger: Keypair,
}

fn code(e: GameErrorCode) -> String {
    format!("Custom({})", 6000 + e as u32)
}

/// `result` must be a refusal with the program error `e`.
fn refused(result: Result<Signature>, e: GameErrorCode, what: &str) -> Result<()> {
    match result {
        Ok(sig) => bail!("{what} should have been refused, but landed: {sig}"),
        Err(err) => {
            let text = solana::redact_urls_in(&format!("{err:#}"));
            ensure!(
                text.contains(&code(e)),
                "{what} was refused for the wrong reason (wanted {}): {text}",
                code(e)
            );
            println!("  refused, as it should be: {what}");
            Ok(())
        }
    }
}

impl Live {
    fn game_pda(&self, game_id: u64) -> Pubkey {
        Pubkey::find_program_address(&[solana::GAME_SEED, &game_id.to_le_bytes()], &self.program).0
    }

    fn read_game(&self, game_id: u64) -> Result<GameAccount> {
        let data = self
            .base
            .get_account_data(&self.game_pda(game_id))
            .context("read game account")?;
        game_account::parse(&data).context("decode game account")
    }

    fn settings(&self) -> Result<WagerWait> {
        let data = self
            .base
            .get_account_data(&solana::config_pda(&self.program))
            .context("read the settings account")?;
        WagerWait::parse(&data).context("decode the fair play settings")
    }

    fn set_settings(&self, review: &Pubkey, wait_secs: i64, min_units: u64) -> Result<()> {
        let ix = solana::update_fair_play_settings_ix(
            &self.program,
            &self.config_authority.pubkey(),
            review,
            wait_secs,
            min_units,
        );
        solana::sign_and_submit(&self.base, &self.config_authority, &[ix])
            .context("update the fair play settings")?;
        Ok(())
    }

    fn finalize(&self, game: &GameAccount, signer: &Keypair, review: bool) -> Result<Signature> {
        let ix = solana::finalize_game_ix(
            &self.program,
            game.game_id,
            &game.white,
            &game.black,
            None,
            &game.fee_payer,
            review.then(|| signer.pubkey()).as_ref(),
            game.usdc_deposit_to(),
        );
        send_as_wallet(&self.base, signer, &[], &[ix])
    }

    fn hold(&self, game_id: u64, signer: &Keypair) -> Result<Signature> {
        let ix = solana::hold_game_ix(&self.program, game_id, &signer.pubkey(), [7u8; 32]);
        send_as_wallet(&self.base, signer, &[], &[ix])
    }

    fn dispute(&self, game_id: u64, player: &Keypair) -> Result<Signature> {
        let ix = client::dispute_game_ix(
            self.program,
            player.pubkey(),
            player.pubkey(),
            game_id,
            "live test",
            [0u8; 32],
            true,
        );
        send_as_wallet(&self.base, player, &[], &[ix])
    }

    /// Creates a wagered game, plays two moves and lets the joiner resign, so the host
    /// wins. `before_the_end` runs while the game is still being played.
    fn finished_game(
        &self,
        game_id: u64,
        before_the_end: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<GameAccount> {
        let (host, joiner, session) = (
            self.host.pubkey(),
            self.joiner.pubkey(),
            self.session.pubkey(),
        );
        let create = [
            client::create_usdc_account_ix(session, client::game_escrow(&self.program, game_id)),
            client::create_game_ix(
                self.program,
                host,
                session,
                game_id,
                WAGER,
                MATCH_TYPE_RATED,
                0,
                300,
                0,
            )?,
            client::authorize_session_key_ix(self.program, host, game_id, session, 7_200, session)?,
        ];
        send_as_wallet(&self.base, &self.host, &[&self.session], &create).context("create game")?;
        let join = [
            client::join_game_ix(self.program, joiner, host, session, game_id, true)?,
            client::authorize_session_key_ix(
                self.program,
                joiner,
                game_id,
                session,
                7_200,
                session,
            )?,
        ];
        send_as_wallet(&self.base, &self.joiner, &[&self.session], &join).context("join game")?;

        let mut board = xfchess_rules::new_game();
        for (index, (mover, uci)) in [(&self.host, "e2e4"), (&self.joiner, "e7e5")]
            .into_iter()
            .enumerate()
        {
            let nonce = index as u64 + 1;
            board.play_uci(uci).map_err(|e| anyhow::anyhow!(e))?;
            let mut move_uci = [0u8; 5];
            move_uci
                .get_mut(..uci.len())
                .context("uci length")?
                .copy_from_slice(uci.as_bytes());
            let ix = solana::record_move_ix(
                &self.program,
                &session,
                &mover.pubkey(),
                solana::MoveInput {
                    game_id,
                    move_uci,
                    next_board: board.compact_board().to_bytes(),
                    nonce,
                    signature: None,
                    parent_nonce: nonce.checked_sub(1),
                },
            )?;
            solana::sign_and_submit(&self.base, &self.session, &[ix])
                .with_context(|| format!("record move {uci}"))?;
        }
        before_the_end(self)?;
        let resign = client::resign_ix(self.program, game_id, joiner)?;
        send_as_wallet(&self.base, &self.joiner, &[], &[resign]).context("resign")?;
        let game = self.read_game(game_id)?;
        ensure!(game.is_finished(), "the game should be finished");
        ensure!(game.winner == Some(host), "the host should have won");
        println!("  game {game_id} finished, won by the host");
        Ok(game)
    }

    /// What each player should receive when `winner` is paid: the pot less our fee.
    fn expected(&self, game: &GameAccount, winner: &Pubkey) -> [u64; 2] {
        let share = |player: Pubkey| {
            if &player == winner {
                game.payout_units()
            } else {
                0
            }
        };
        [share(self.host.pubkey()), share(self.joiner.pubkey())]
    }

    fn balances(&self) -> Result<[u64; 2]> {
        Ok([
            live::usdc_of(&self.base, &self.host.pubkey())?,
            live::usdc_of(&self.base, &self.joiner.pubkey())?,
        ])
    }

    fn check_paid(&self, before: [u64; 2], expected: [u64; 2]) -> Result<()> {
        let after = self.balances()?;
        for (name, ((before, after), want)) in ["host", "joiner"]
            .into_iter()
            .zip(before.into_iter().zip(after).zip(expected))
        {
            let paid = after.saturating_sub(before);
            println!("  {name} received {paid} USDC units");
            ensure!(
                paid == want,
                "{name} should receive {want} USDC units, got {paid}"
            );
        }
        Ok(())
    }

    fn run(&self, run: u64) -> Result<()> {
        let id = |offset: u64| 9_300_000_000 + run * 3 + offset;

        println!("A: held, then decided against the result");
        let game = self.finished_game(id(0), |live| {
            // E9: a game still being played cannot be disputed.
            refused(
                live.dispute(id(0), &live.joiner),
                GameErrorCode::GameNotFinishedForDispute,
                "a dispute while the game is still being played",
            )
        })?;
        // E4: nobody settles a wager during the wait.
        refused(
            self.finalize(&game, &self.session, false),
            GameErrorCode::WagerWaitNotOver,
            "settling during the wait",
        )?;
        // E7: only the review key holds.
        refused(
            self.hold(id(0), &self.stranger),
            GameErrorCode::NotReviewAuthority,
            "a hold signed by another key",
        )?;
        let review_before = self.base.get_balance(&self.review.pubkey())?;
        self.hold(id(0), &self.review).context("hold")?;
        ensure!(
            self.read_game(id(0))?.status == game_account::STATUS_DISPUTED,
            "the held game should be disputed"
        );
        println!("  held by the review key");
        ensure!(
            self.finalize(&game, &self.review, true).is_err(),
            "a held wager must not be paid"
        );
        println!("  refused, as it should be: paying a held wager");
        let decide = solana::resolve_dispute_ix(
            &self.program,
            id(0),
            &game.white,
            &game.black,
            &self.review.pubkey(),
            "fair play review decided",
            Some(&self.joiner.pubkey()),
            game.usdc_deposit_to(),
        );
        send_as_wallet(&self.base, &self.review, &[], &[decide]).context("decide the hold")?;
        let decided = self.read_game(id(0))?;
        ensure!(decided.is_finished(), "a decided hold is finished again");
        ensure!(
            decided.winner == Some(self.joiner.pubkey()),
            "the decision should name the joiner"
        );
        let before = self.balances()?;
        self.finalize(&decided, &self.review, true)
            .context("pay the decision")?;
        self.check_paid(before, self.expected(&decided, &self.joiner.pubkey()))?;
        // E8: the review key pays fees and rent and is never paid.
        let review_after = self.base.get_balance(&self.review.pubkey())?;
        ensure!(
            review_after <= review_before,
            "the review key gained {} lamports",
            review_after - review_before
        );
        println!("  the review key gained nothing");

        println!("B: checked clean and paid at once");
        let game = self.finished_game(id(1), |_| Ok(()))?;
        let before = self.balances()?;
        self.finalize(&game, &self.review, true)
            .context("fast payment")?;
        self.check_paid(before, self.expected(&game, &self.host.pubkey()))?;

        println!("C: the wait runs out");
        let game = self.finished_game(id(2), |_| Ok(()))?;
        refused(
            self.finalize(&game, &self.stranger, false),
            GameErrorCode::WagerWaitNotOver,
            "settling during the wait",
        )?;
        std::thread::sleep(Duration::from_secs(WAIT_SECS as u64 + 15));
        // E6: a hold after the wait is too late.
        refused(
            self.hold(id(2), &self.review),
            GameErrorCode::WagerWaitOver,
            "a hold after the wait",
        )?;
        // E5 and E13: after the wait anyone may settle; the winner is paid.
        let before = self.balances()?;
        self.finalize(&game, &self.stranger, false)
            .context("settle after the wait")?;
        self.check_paid(before, self.expected(&game, &self.host.pubkey()))?;
        Ok(())
    }

    fn return_funds(&self) {
        for wallet in [&self.host, &self.joiner] {
            live::return_usdc(&self.base, wallet, &self.funder, 0);
        }
        for wallet in [&self.host, &self.joiner, &self.session, &self.stranger] {
            live::return_funds(&self.base, wallet, &self.funder.pubkey());
        }
    }
}

#[test]
#[ignore = "live devnet: needs ~0.2 SOL, 8 test USDC and the review and settings keys; pass --ignored"]
fn wager_fair_play_rules_hold_on_devnet() -> Result<()> {
    let live = Live {
        base: solana::make_rpc(&solana::rpc_url_or_devnet())?,
        program: PROGRAM_ID.parse()?,
        funder: live::keypair_from("XFCHESS_LIVE_FUNDER")?,
        review: live::keypair_from("XFCHESS_LIVE_REVIEW")?,
        config_authority: live::keypair_from("XFCHESS_LIVE_CONFIG_AUTHORITY")?,
        host: Keypair::new(),
        joiner: Keypair::new(),
        session: Keypair::new(),
        stranger: Keypair::new(),
    };
    let previous = live.settings()?;
    println!(
        "settings before: review key {}, wait {} s, no wait below {} USDC units",
        previous
            .review
            .map_or("not set".to_string(), |k| k.to_string()),
        previous.wait_secs,
        previous.min_units
    );

    let result = (|| {
        let mut fund = vec![
            (live.host.pubkey(), PLAYER_FUNDS),
            (live.joiner.pubkey(), PLAYER_FUNDS),
            (live.session.pubkey(), SESSION_FUNDS),
            (live.stranger.pubkey(), STRANGER_FUNDS),
        ];
        let review_balance = live.base.get_balance(&live.review.pubkey())?;
        if review_balance < REVIEW_FLOOR {
            fund.push((live.review.pubkey(), REVIEW_FLOOR - review_balance));
        }
        let fund: Vec<_> = fund
            .into_iter()
            .map(|(to, lamports)| {
                solana_system_interface::instruction::transfer(&live.funder.pubkey(), &to, lamports)
            })
            .collect();
        solana::sign_and_submit(&live.base, &live.funder, &fund).context("fund test wallets")?;
        // The host wins two of the three games, so the joiner needs the more.
        live::give_usdc(
            &live.base,
            &live.funder,
            &[
                (live.host.pubkey(), 2 * WAGER),
                (live.joiner.pubkey(), 2 * WAGER),
            ],
        )?;

        live.set_settings(&live.review.pubkey(), WAIT_SECS, 0)?;
        let run = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        for (wallet, side) in [(&live.host, 'h'), (&live.joiner, 'j')] {
            let profile = client::init_profile_ix(
                live.program,
                wallet.pubkey(),
                format!("f{side}{run}"),
                "GB".to_string(),
                631_152_000, // 1 January 1990
            )?;
            send_as_wallet(&live.base, wallet, &[], &[profile]).context("create profile")?;
        }
        live.run(run)
    })();

    let restored = live.set_settings(
        &previous.review.unwrap_or_default(),
        previous.wait_secs,
        previous.min_units,
    );
    live.return_funds();
    result?;
    restored.context("put the settings back")?;
    println!("settings put back");
    Ok(())
}
