use super::*;

use crate::multiplayer::network::vps::GameSetup;

pub fn spawn_create_game(
    rpc_url: String,
    wallet_pubkey: Pubkey,
    stake_units: u64,
    match_type: u8,
    time_base: u32,
    time_inc: u32,
    tx: oneshot::Sender<Result<u64, String>>,
) {
    crate::core::net_task::spawn_detached("lobby", move || {
        let game_id: u64 = rand::random();
        let setup = GameSetup::Create {
            stake_units,
            rated: match_type == 1,
            base_time_seconds: u64::from(time_base),
            increment_seconds: time_inc as u16,
        };
        let label = if stake_units > 0 {
            "Creating wagered game"
        } else {
            "Creating game"
        };
        // Only wallets with profile + email + KYC may create a wagered match.
        let result = if stake_units > 0 {
            crate::multiplayer::network::vps::identity::require_wager_eligibility(
                &wallet_pubkey.to_string(),
            )
        } else {
            Ok(())
        }
        .and_then(|()| set_up_game(&rpc_url, wallet_pubkey, game_id, setup, label));
        if result.is_ok() && stake_units > 0 {
            crate::multiplayer::solana::wager_recovery::record(game_id);
        }
        let _ = tx.send(result.map(|()| game_id));
    });
}

/// Creates or joins a game: the server builds the transaction and pays its network cost,
/// the player signs it once, and the server co-signs and confirms it.
pub(super) fn set_up_game(
    rpc_url: &str,
    wallet: Pubkey,
    game_id: u64,
    setup: GameSetup,
    label: &str,
) -> Result<(), String> {
    use crate::multiplayer::vps_client;

    let start = std::time::Instant::now();
    let prepared = vps_client::create_session(game_id, &wallet.to_string(), setup)?;
    let session_key: Pubkey = prepared
        .session_pubkey
        .parse()
        .map_err(|e| format!("parse session_pubkey: {e}"))?;
    info!("[LOBBY] game {game_id} prepared in {:?}", start.elapsed());
    let signed = crate::multiplayer::solana::wallet_signer::sign_for_server(
        rpc_url,
        &prepared.transaction,
        session_key,
        label,
    )?;
    // Activation waits for the server to confirm the transaction.
    vps_client::activate_session(game_id, &signed)?;
    info!(
        "[LOBBY] game {game_id} is on chain after {:?}",
        start.elapsed()
    );
    Ok(())
}
