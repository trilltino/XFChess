//! Opt-in live devnet run of a wagered game from create to payout, with two
//! throwaway wallets. It covers what local tests cannot: a resignation and a draw
//! agreement signed by the player's own wallet and accepted by the rollup the game
//! is delegated to, followed by the payout on the base layer.
//!
//! The wallet steps use the client's instruction builders and its order of work
//! (v0 message, finalized blockhash, simulate, sign, submit). The session key steps
//! use the backend's own builders and submit helpers.
//!
//! Set XFCHESS_LIVE_FUNDER to a devnet keypair file holding at least 0.15 SOL and
//! 8 test USDC (https://faucet.circle.com). What is
//! left in the throwaway wallets goes back to it; about 0.03 SOL stays in rent and fees.
//! Set XFCHESS_LIVE_REVIEW to the review key's file: the program holds a finished wager
//! for the wager wait unless the review key signs, as the server does for a clean game.
//! Run cargo test -p backend --test wagered_settlement_live -- --ignored --nocapture.

mod live;

use anyhow::{anyhow, ensure, Context as _, Result};
use backend::signing::solana::{self, game_account, game_account::GameAccount};
use live::{send_as_wallet, wait_for, PROGRAM_ID};
use solana_client::{rpc_client::RpcClient, rpc_request::RpcRequest};
use solana_sdk::{
    pubkey::Pubkey,
    signature::{Keypair, Signer},
};
use xfchess_client_solana::instructions as client;

const ROUTER: &str = "https://devnet-router.magicblock.app";
/// 2 USDC, the smallest stake there is.
const WAGER: u64 = 2_000_000;
const PLAYER_FUNDS: u64 = 40_000_000;
const SESSION_FUNDS: u64 = 25_000_000;
/// `MatchType::Rated`: the settlement path with every deduction in it.
const MATCH_TYPE_RATED: u8 = 1;
struct Live {
    base: RpcClient,
    program: Pubkey,
    funder: Keypair,
    host: Keypair,
    joiner: Keypair,
    session: Keypair,
    review: Keypair,
}

#[derive(Clone, Copy)]
enum Ending {
    JoinerResigns,
    AgreedDraw,
}

impl Live {
    fn game_pda(&self, game_id: u64) -> Pubkey {
        Pubkey::find_program_address(&[solana::GAME_SEED, &game_id.to_le_bytes()], &self.program).0
    }

    fn read_game(&self, rpc: &RpcClient, game_id: u64) -> Result<GameAccount> {
        let data = rpc
            .get_account_data(&self.game_pda(game_id))
            .context("read game account")?;
        game_account::parse(&data).context("decode game account")
    }

    /// The validator the delegated game lives on, from MagicBlock's router.
    fn rollup_for(&self, game_id: u64) -> Result<RpcClient> {
        let router = solana::make_rpc(ROUTER)?;
        let pda = self.game_pda(game_id).to_string();
        wait_for("the router to report the delegation", || {
            let status: serde_json::Value = router.send(
                RpcRequest::Custom {
                    method: "getDelegationStatus",
                },
                serde_json::json!([pda]),
            )?;
            if status["isDelegated"].as_bool() != Some(true) {
                return Ok(None);
            }
            let endpoint = status["fqdn"].as_str().context("router gave no endpoint")?;
            println!("  rollup: {endpoint}");
            Ok(Some(solana::make_rpc(endpoint)?))
        })
    }

    fn play(&self, er: &RpcClient, game_id: u64, moves: &[(&Keypair, &str)]) -> Result<()> {
        let mut board = xfchess_rules::new_game();
        for (index, (mover, uci)) in moves.iter().enumerate() {
            let nonce = index as u64 + 1;
            board.play_uci(uci).map_err(|e| anyhow!(e))?;
            let mut move_uci = [0u8; 5];
            move_uci
                .get_mut(..uci.len())
                .context("uci length")?
                .copy_from_slice(uci.as_bytes());
            let ix = solana::record_move_ix(
                &self.program,
                &self.session.pubkey(),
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
            let sig = solana::sign_and_submit_er(er, &self.session, &[ix])
                .with_context(|| format!("record move {uci}"))?;
            println!("  move {uci}: {sig}");
        }
        Ok(())
    }

    fn run(&self, game_id: u64, ending: Ending) -> Result<()> {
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
        let sig = send_as_wallet(&self.base, &self.host, &[&self.session], &create)
            .context("create game")?;
        println!("  created: {sig}");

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
        let sig = send_as_wallet(&self.base, &self.joiner, &[&self.session], &join)
            .context("join game")?;
        println!("  joined: {sig}");

        let delegate = solana::delegate_game_ix(&self.program, game_id, &session, &session)?;
        let sig = solana::sign_and_submit(&self.base, &self.session, &[delegate])
            .context("delegate game")?;
        println!("  delegated: {sig}");

        let er = self.rollup_for(game_id)?;
        wait_for("the rollup to load the game", || {
            Ok(self.read_game(&er, game_id).ok())
        })?;
        self.play(
            &er,
            game_id,
            &[(&self.host, "e2e4"), (&self.joiner, "e7e5")],
        )?;

        match ending {
            Ending::JoinerResigns => {
                let resign = client::resign_ix(self.program, game_id, joiner)?;
                let sig = send_as_wallet(&er, &self.joiner, &[], &[resign])
                    .context("wallet-signed resign on the rollup")?;
                println!("  resigned: {sig}");
            }
            Ending::AgreedDraw => {
                let offer = client::offer_draw_ix(self.program, game_id, host)?;
                let sig = send_as_wallet(&er, &self.host, &[], &[offer])
                    .context("wallet-signed draw offer on the rollup")?;
                println!("  draw offered: {sig}");
                let accept = client::accept_draw_ix(self.program, game_id, joiner)?;
                let sig = send_as_wallet(&er, &self.joiner, &[], &[accept])
                    .context("wallet-signed draw acceptance on the rollup")?;
                println!("  draw accepted: {sig}");
            }
        }
        ensure!(
            self.read_game(&er, game_id)?.is_finished(),
            "the rollup copy should be finished"
        );

        let undelegate = solana::undelegate_game_ix(&self.program, &session, game_id)?;
        let sig = solana::sign_and_submit_er(&er, &self.session, &[undelegate])
            .context("undelegate game")?;
        println!("  undelegated: {sig}");
        let delegation_program: Pubkey = solana::DELEGATION_PROGRAM_ID.parse()?;
        let game = wait_for("the finished game to return to the base layer", || {
            let account = self.base.get_account(&self.game_pda(game_id))?;
            if account.owner == delegation_program {
                return Ok(None);
            }
            Ok(game_account::parse(&account.data).filter(GameAccount::is_finished))
        })?;

        let winner = match ending {
            Ending::JoinerResigns => Some(host),
            Ending::AgreedDraw => None,
        };
        ensure!(game.winner == winner, "wrong winner: {:?}", game.winner);

        let before = [
            live::usdc_of(&self.base, &host)?,
            live::usdc_of(&self.base, &joiner)?,
        ];
        let finalize = solana::finalize_game_ix(
            &self.program,
            game_id,
            &host,
            &joiner,
            None,
            &game.fee_payer,
            Some(&self.review.pubkey()),
            game.usdc_deposit_to(),
        );
        let sig =
            send_as_wallet(&self.base, &self.review, &[], &[finalize]).context("finalize game")?;
        println!("  paid out: {sig}");
        let after = [
            live::usdc_of(&self.base, &host)?,
            live::usdc_of(&self.base, &joiner)?,
        ];

        let shares = match ending {
            Ending::JoinerResigns => [game.payout_units(), 0],
            Ending::AgreedDraw => [game.payout_units(); 2],
        };
        for ((name, (before, after)), share) in ["host", "joiner"]
            .into_iter()
            .zip(before.into_iter().zip(after))
            .zip(shares)
        {
            let paid = after.saturating_sub(before);
            println!("  {name} received {paid} USDC units (staked {WAGER})");
            ensure!(
                paid == share,
                "{name} should receive {share} USDC units, got {paid}"
            );
        }
        Ok(())
    }

    /// Send whatever the throwaway wallets still hold back to the funder.
    fn return_funds(&self) {
        for wallet in [&self.host, &self.joiner] {
            live::return_usdc(&self.base, wallet, &self.funder, 0);
        }
        for wallet in [&self.host, &self.joiner, &self.session] {
            live::return_funds(&self.base, wallet, &self.funder.pubkey());
        }
    }
}

#[test]
#[ignore = "live devnet: needs ~0.15 SOL and 8 test USDC; set XFCHESS_LIVE_FUNDER and XFCHESS_LIVE_REVIEW and pass --ignored"]
fn wallet_signed_resign_and_agreed_draw_pay_out_after_the_rollup() -> Result<()> {
    let live = Live {
        base: solana::make_rpc(&solana::rpc_url_or_devnet())?,
        program: PROGRAM_ID.parse()?,
        funder: live::keypair_from("XFCHESS_LIVE_FUNDER")?,
        host: Keypair::new(),
        joiner: Keypair::new(),
        session: Keypair::new(),
        review: live::keypair_from("XFCHESS_LIVE_REVIEW")?,
    };

    let result = (|| {
        let fund = [
            (&live.host, PLAYER_FUNDS),
            (&live.joiner, PLAYER_FUNDS),
            (&live.session, SESSION_FUNDS),
        ]
        .map(|(wallet, lamports)| {
            solana_system_interface::instruction::transfer(
                &live.funder.pubkey(),
                &wallet.pubkey(),
                lamports,
            )
        });
        solana::sign_and_submit(&live.base, &live.funder, &fund).context("fund test wallets")?;
        live::give_usdc(
            &live.base,
            &live.funder,
            &[
                (live.host.pubkey(), 2 * WAGER),
                (live.joiner.pubkey(), 2 * WAGER),
            ],
        )?;

        let run = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        for (wallet, side) in [(&live.host, 'h'), (&live.joiner, 'j')] {
            let profile = client::init_profile_ix(
                live.program,
                wallet.pubkey(),
                format!("t{side}{run}"),
                "GB".to_string(),
                631_152_000, // 1 January 1990
            )?;
            send_as_wallet(&live.base, wallet, &[], &[profile]).context("create profile")?;
        }

        for (offset, name, ending) in [
            (0, "joiner resigns", Ending::JoinerResigns),
            (1, "agreed draw", Ending::AgreedDraw),
        ] {
            let game_id = 9_200_000_000 + run * 2 + offset;
            println!("{name} (game {game_id})");
            live.run(game_id, ending).context(name)?;
        }
        Ok(())
    })();
    live.return_funds();
    result
}
