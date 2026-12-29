//! `POST /game/{id}/action`: a player's own action on their game's account, built and paid
//! for by the server and signed by the player.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use solana_sdk::{instruction::Instruction, pubkey::Pubkey};
use tracing::warn;
use xfchess_client_solana::instructions as ix;

use crate::signing::solana::{
    self,
    game_account::{GameAccount, STATUS_WAITING_FOR_OPPONENT},
    usdc_accounts::ensure_usdc_accounts,
};
use crate::signing::{sponsor, AppState};

/// After this an unjoined wager is taken back with `withdraw_expired_wager`.
const UNJOINED_EXPIRES_SECS: i64 = 86_400;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GameAction {
    Resign,
    OfferDraw,
    AcceptDraw,
    /// A FIDE claim against the position with `expected_nonce`.
    ClaimDraw {
        repetition: bool,
        /// The declared move of a prospective claim, in UCI.
        #[serde(default)]
        intended: Option<String>,
        expected_nonce: u64,
        claim_nonce: u64,
    },
    /// Calls the game off and returns the stakes, when the program allows it.
    Cancel,
    Dispute {
        reason: String,
    },
}

impl GameAction {
    fn name(&self) -> &'static str {
        match self {
            Self::Resign => "resign",
            Self::OfferDraw => "offer_draw",
            Self::AcceptDraw => "accept_draw",
            Self::ClaimDraw { .. } => "claim_draw",
            Self::Cancel => "cancel",
            Self::Dispute { .. } => "dispute",
        }
    }
}

#[derive(Serialize)]
pub struct GameActionResp {
    /// Base64, for the wallet to sign and send.
    pub transaction: String,
    /// Where to send it when the game is on the rollup; otherwise the usual RPC.
    pub er_endpoint: Option<String>,
}

fn uci_bytes(uci: &str) -> Option<[u8; 5]> {
    let bytes = uci.as_bytes();
    let mut out = [0u8; 5];
    out.get_mut(..bytes.len())?.copy_from_slice(bytes);
    (uci.is_ascii() && bytes.len() >= 4).then_some(out)
}

fn instruction(
    program_id: Pubkey,
    action: &GameAction,
    game: &GameAccount,
    player: Pubkey,
    fee_payer: Pubkey,
    now: i64,
) -> anyhow::Result<Instruction> {
    let game_id = game.game_id;
    let deposit_to = game.usdc_deposit_to().copied();
    match action {
        GameAction::Resign => ix::resign_ix(program_id, game_id, player),
        GameAction::OfferDraw => ix::offer_draw_ix(program_id, game_id, player),
        GameAction::AcceptDraw => ix::accept_draw_ix(program_id, game_id, player),
        GameAction::ClaimDraw {
            repetition,
            intended,
            expected_nonce,
            claim_nonce,
        } => {
            let intended = intended
                .as_deref()
                .map(|uci| uci_bytes(uci).ok_or_else(|| anyhow::anyhow!("not a move: {uci}")))
                .transpose()?;
            ix::claim_draw_ix(
                program_id,
                game_id,
                player,
                None,
                *expected_nonce,
                *claim_nonce,
                intended,
                *repetition,
            )
        }
        GameAction::Cancel
            if game.status == STATUS_WAITING_FOR_OPPONENT
                && now > game.created_at + UNJOINED_EXPIRES_SECS =>
        {
            Ok(ix::withdraw_expired_wager_ix(
                program_id, player, game_id, deposit_to,
            ))
        }
        GameAction::Cancel => ix::cancel_game_ix(
            program_id, player, game.white, game.black, game_id, deposit_to,
        ),
        GameAction::Dispute { reason } => {
            use sha2::{Digest as _, Sha256};
            Ok(ix::dispute_game_ix(
                program_id,
                player,
                fee_payer,
                game_id,
                reason,
                Sha256::digest(reason.as_bytes()).into(),
                game.staked_in_usdc,
            ))
        }
    }
}

pub async fn build_game_action(
    State(state): State<AppState>,
    Path(game_id): Path<u64>,
    caller: crate::signing::auth::RequireWallet,
    Json(action): Json<GameAction>,
) -> Result<Json<GameActionResp>, sponsor::Refusal> {
    let unavailable = |e: String| {
        let e = solana::redact_urls_in(&e);
        warn!("[game-action] game {game_id}: {e}");
        (
            StatusCode::BAD_GATEWAY,
            "Could not reach the game; try again".to_string(),
        )
    };
    let player: Pubkey = caller
        .0
        .parse()
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid wallet".to_string()))?;
    let program_id = state.program_id;
    let game_pda =
        Pubkey::find_program_address(&[solana::GAME_SEED, &game_id.to_le_bytes()], &program_id).0;

    let base = state.solana_rpc.clone();
    let account = tokio::task::spawn_blocking(move || {
        base.get_account_with_commitment(&game_pda, base.commitment())
    })
    .await
    .map_err(|e| unavailable(e.to_string()))?
    .map_err(|e| unavailable(e.to_string()))?
    .value
    .ok_or((
        StatusCode::NOT_FOUND,
        "This game is no longer on chain".to_string(),
    ))?;
    let on_rollup = account.owner.to_string() == solana::DELEGATION_PROGRAM_ID;
    // Who plays and what is staked do not change on the rollup, so the base copy will do.
    let game = solana::game_account::parse(&account.data)
        .ok_or_else(|| unavailable("could not decode the game".into()))?;
    if game.white != player && game.black != player {
        return Err((
            StatusCode::FORBIDDEN,
            "Only the game's two players may do this".to_string(),
        ));
    }
    if on_rollup && matches!(action, GameAction::Cancel | GameAction::Dispute { .. }) {
        return Err((
            StatusCode::CONFLICT,
            "The game is still being played; try again once it has settled".to_string(),
        ));
    }
    let rpc = if on_rollup {
        solana::routing::er_rpc_for_game(&state.config, game_id)
            .await
            .map_err(unavailable)?
    } else {
        state.solana_rpc.clone()
    };
    let er_endpoint = on_rollup.then(|| rpc.url());
    sponsor::allow(&state, &caller.0, action.name(), sponsor::Purpose::UnderWay).await?;

    let now = chrono::Utc::now().timestamp();
    let transaction = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<String>> {
        let Some(payer) = sponsor::funded_payer(&state, &state.solana_rpc)? else {
            return Ok(None);
        };
        if game.staked_in_usdc && matches!(action, GameAction::Cancel) {
            let players: Vec<Pubkey> = [game.white, game.black]
                .into_iter()
                .filter(|key| *key != Pubkey::default())
                .collect();
            ensure_usdc_accounts(&state.solana_rpc, payer, &players)?;
        }
        use solana_sdk::signature::Signer as _;
        let ix = instruction(program_id, &action, &game, player, payer.pubkey(), now)?;
        Ok(Some(sponsor::encode(&sponsor::paid_by(
            &rpc,
            payer,
            &[ix],
        )?)?))
    })
    .await
    .map_err(|e| unavailable(e.to_string()))?
    .map_err(|e| unavailable(format!("{e:#}")))?
    .ok_or_else(sponsor::dry)?;
    Ok(Json(GameActionResp {
        transaction,
        er_endpoint,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_name_an_action_and_never_carry_a_transaction() -> anyhow::Result<()> {
        let parse = serde_json::from_str::<GameAction>;
        assert_eq!(parse(r#"{"action":"offer_draw"}"#)?.name(), "offer_draw");
        let claim = parse(
            r#"{"action":"claim_draw","repetition":true,"intended":"e2e4",
                "expected_nonce":9,"claim_nonce":1}"#,
        )?;
        assert_eq!(claim.name(), "claim_draw");
        assert!(parse(r#"{"action":"sign","transaction":"AQAB"}"#).is_err());
        assert_eq!(uci_bytes("e7e8q"), Some(*b"e7e8q"));
        assert_eq!(uci_bytes("e2e4"), Some(*b"e2e4\0"));
        assert_eq!(uci_bytes("e2"), None);
        assert_eq!(uci_bytes("e7e8qq"), None);
        Ok(())
    }
}
