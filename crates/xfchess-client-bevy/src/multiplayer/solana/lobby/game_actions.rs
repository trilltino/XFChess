use super::*;

/// What the player does to a running wagered game that the Game account must record
/// for it to settle: a resignation or an agreed draw only pays out once the account
/// says `Finished`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameChainAction {
    Resign,
    OfferDraw,
    AcceptDraw,
    /// A formal FIDE claim (Articles 9.2/9.3). Not withdrawable once submitted.
    ClaimDraw {
        repetition: bool,
        /// The irrevocably declared legal intended move, if the claim is prospective.
        intended: Option<[u8; 5]>,
        /// The position the player saw: a claim never silently moves to a later one.
        expected_nonce: u64,
    },
}

impl GameChainAction {
    fn wallet_label(self) -> &'static str {
        match self {
            Self::Resign => "Resigning",
            Self::OfferDraw => "Offering draw",
            Self::AcceptDraw => "Accepting draw",
            Self::ClaimDraw { .. } => "Claiming draw",
        }
    }

    /// The request that has the server build this action.
    fn request(self, claim_nonce: Option<u64>) -> serde_json::Value {
        match self {
            Self::Resign => serde_json::json!({ "action": "resign" }),
            Self::OfferDraw => serde_json::json!({ "action": "offer_draw" }),
            Self::AcceptDraw => serde_json::json!({ "action": "accept_draw" }),
            Self::ClaimDraw {
                repetition,
                intended,
                expected_nonce,
            } => serde_json::json!({
                "action": "claim_draw",
                "repetition": repetition,
                "intended": intended.map(|uci| {
                    String::from_utf8_lossy(&uci).trim_end_matches('\0').to_string()
                }),
                "expected_nonce": expected_nonce,
                "claim_nonce": claim_nonce,
            }),
        }
    }
}

/// A delegated game lives on the rollup, not the base layer: a transaction sent to
/// the base RPC for it is refused. Pick the endpoint the account is on right now.
fn resolve_game_rpc(base_rpc_url: &str, game_id: u64) -> Result<String, String> {
    let program_id: Pubkey = SOLANA_PROGRAM_ID
        .parse()
        .map_err(|e| format!("program id: {e}"))?;
    let delegation_program: Pubkey = crate::multiplayer::rollup::magicblock::DELEGATION_PROGRAM_ID
        .parse()
        .map_err(|e| format!("delegation program id: {e}"))?;
    let pda = Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let base =
        RpcClient::new_with_commitment(base_rpc_url.to_string(), CommitmentConfig::confirmed());
    match base.get_account(&pda) {
        Ok(account) if account.owner == delegation_program => {
            crate::multiplayer::network::vps::game::game_er_endpoint(game_id)
        }
        Ok(_) => Ok(base_rpc_url.to_string()),
        Err(e) => Err(format!(
            "Transaction simulation: could not read the game: {e}"
        )),
    }
}

/// Failures that happen before the wallet is asked to sign (the simulation, the
/// server not reaching the game) say nothing about the player's intent and are worth
/// retrying: a draw acceptance can race the offer reaching the chain, and a game can move
/// between the base layer and the rollup mid-settlement.
fn is_retryable(error: &str) -> bool {
    error.starts_with("Transaction simulation") || error.starts_with("Could not reach the game")
}

/// Has the server build an action, and the wallet sign it, wherever the game lives.
pub(super) fn sign_action(
    base_rpc_url: &str,
    game_id: u64,
    request: &serde_json::Value,
    label: &str,
) -> Result<solana_sdk::signature::Signature, String> {
    use crate::multiplayer::solana::wallet_signer::{
        sign_and_send_b64, sign_and_send_b64_to_rollup,
    };
    let built = crate::multiplayer::network::vps::game::game_action(game_id, request)?;
    match built.er_endpoint.as_deref() {
        Some(endpoint) => sign_and_send_b64_to_rollup(endpoint, &built.transaction, label),
        None => sign_and_send_b64(base_rpc_url, &built.transaction, label),
    }
}

const MAX_ATTEMPTS: u32 = 6;
const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// Send `action`, signed in the wallet, to wherever the game lives.
/// Blocking; call from a background thread.
pub fn submit_game_action(
    action: GameChainAction,
    base_rpc_url: &str,
    game_id: u64,
) -> Result<solana_sdk::signature::Signature, String> {
    let mut last_error = String::new();
    for attempt in 1..=MAX_ATTEMPTS {
        let claim_nonce = match action {
            GameChainAction::ClaimDraw { expected_nonce, .. } => {
                claim_nonce_for(base_rpc_url, game_id, expected_nonce).map(Some)
            }
            _ => Ok(None),
        };
        let result = claim_nonce.and_then(|nonce| {
            sign_action(
                base_rpc_url,
                game_id,
                &action.request(nonce),
                action.wallet_label(),
            )
        });
        match result {
            Ok(sig) => {
                info!("[GAME-ACTION] {action:?} confirmed on-chain for game {game_id}: {sig}");
                return Ok(sig);
            }
            Err(e) if attempt < MAX_ATTEMPTS && is_retryable(&e) => {
                warn!("[GAME-ACTION] {action:?} attempt {attempt} not ready ({e}); retrying");
                last_error = e;
                std::thread::sleep(RETRY_DELAY);
            }
            Err(e) => {
                error!("[GAME-ACTION] {action:?} failed for game {game_id}: {e}");
                return Err(e);
            }
        }
    }
    Err(last_error)
}

/// The next unused claim nonce kept in the versioned FIDE tail of a Game account,
/// or `None` for a legacy-sized account that has no FIDE state.
pub fn claim_nonce_from_account(data: &[u8]) -> Option<u64> {
    use xfchess_game::fide::{FIDE_GAME_SPACE, LEGACY_GAME_SPACE};
    if data.len() != FIDE_GAME_SPACE {
        return None;
    }
    let tail = data.get(LEGACY_GAME_SPACE..)?;
    Some(u64::from_le_bytes(tail.get(17..25)?.try_into().ok()?))
}

/// The claim nonce for a claim against the live position. It comes from the account
/// itself, never from client-local state, and only while the position is still the one
/// the player saw.
fn claim_nonce_for(base_rpc_url: &str, game_id: u64, expected_nonce: u64) -> Result<u64, String> {
    let program_id: Pubkey = SOLANA_PROGRAM_ID
        .parse()
        .map_err(|e| format!("program id: {e}"))?;
    let rpc_url = resolve_game_rpc(base_rpc_url, game_id)?;
    let pda = Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let client = RpcClient::new_with_commitment(rpc_url, CommitmentConfig::confirmed());
    let account = client
        .get_account(&pda)
        .map_err(|e| format!("Transaction simulation: could not read the game: {e}"))?;
    let game = crate::multiplayer::solana::wager_recovery::decode_game(&account.data)
        .ok_or_else(|| "the game account could not be decoded".to_string())?;
    if game.nonce != expected_nonce {
        return Err(
            "The position changed before the claim was sent; nothing was claimed.".to_string(),
        );
    }
    claim_nonce_from_account(&account.data)
        .ok_or_else(|| "this game predates FIDE claims and cannot take one".to_string())
}

/// What the program decided about a filed claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimResult {
    /// Correct: the Game account is finished as a draw.
    Drawn,
    /// Incorrect: the game goes on, and the declared move (if any) is now binding.
    Continues { mandatory_move: Option<String> },
    /// Finished some other way (the opponent's move or a timeout got there first).
    Elsewhere,
}

/// Read the result of a claim from the Game account after it confirmed. The
/// program, not this client, decides; the FIDE tail holds the binding move.
pub fn read_claim_result(base_rpc_url: &str, game_id: u64) -> Result<ClaimResult, String> {
    use xfchess_game::fide::{FIDE_GAME_SPACE, LEGACY_GAME_SPACE};
    use xfchess_game::state::{GameResult, GameStatus};
    let program_id: Pubkey = SOLANA_PROGRAM_ID
        .parse()
        .map_err(|e| format!("program id: {e}"))?;
    let rpc_url = resolve_game_rpc(base_rpc_url, game_id)?;
    let pda = Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let client = RpcClient::new_with_commitment(rpc_url, CommitmentConfig::confirmed());
    let account = client
        .get_account(&pda)
        .map_err(|e| format!("could not read the game: {e}"))?;
    let game = crate::multiplayer::solana::wager_recovery::decode_game(&account.data)
        .ok_or_else(|| "the game account could not be decoded".to_string())?;
    match game.status {
        GameStatus::Finished if game.result == GameResult::Draw => Ok(ClaimResult::Drawn),
        GameStatus::Active => {
            let tail = (account.data.len() == FIDE_GAME_SPACE)
                .then(|| account.data.get(LEGACY_GAME_SPACE..))
                .flatten()
                .ok_or_else(|| "this game has no FIDE state".to_string())?;
            let mandatory_move = (tail.get(11) == Some(&1))
                .then(|| tail.get(12..17))
                .flatten()
                .map(|bytes| {
                    bytes
                        .iter()
                        .take_while(|&&b| b != 0)
                        .map(|&b| b as char)
                        .collect::<String>()
                });
            Ok(ClaimResult::Continues { mandatory_move })
        }
        _ => Ok(ClaimResult::Elsewhere),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_failures_before_the_wallet_prompt_are_retried() {
        assert!(is_retryable(
            "Transaction simulation failed: custom program error: 0x1778"
        ));
        assert!(is_retryable("Could not reach the game; try again"));
        assert!(!is_retryable("Wallet request was rejected"));
        assert!(!is_retryable("Wallet changed the requested transaction"));
        assert!(!is_retryable("Could not locate the live game (503): busy"));
    }

    #[test]
    fn a_claim_names_the_position_and_the_declared_move() {
        let claim = GameChainAction::ClaimDraw {
            repetition: true,
            intended: Some(*b"e2e4\0"),
            expected_nonce: 9,
        };
        assert_eq!(
            claim.request(Some(1)),
            serde_json::json!({
                "action": "claim_draw",
                "repetition": true,
                "intended": "e2e4",
                "expected_nonce": 9,
                "claim_nonce": 1,
            })
        );
    }
}
