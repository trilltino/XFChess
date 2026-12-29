use super::*;

pub fn spawn_lookup_game(
    rpc_url: String,
    game_id: u64,
    tx: oneshot::Sender<Result<(u64, u64, Pubkey), String>>,
) {
    let program_id: solana_sdk::pubkey::Pubkey = SOLANA_PROGRAM_ID.parse().unwrap_or_default();

    crate::core::net_task::spawn_detached("lobby", move || {
        futures_lite::future::block_on(async move {
            let result = async_lookup_game(rpc_url, program_id, game_id).await;
            let _ = tx.send(result);
        })
    });
}

pub fn spawn_poll_game_start(game_id: u64, tx: oneshot::Sender<Result<(), String>>) {
    crate::core::net_task::spawn_detached("lobby", move || {
        futures_lite::future::block_on(async move {
            let result = async_poll_game_start(game_id).await;
            let _ = tx.send(result);
        })
    });
}

pub fn spawn_poll_opponent_joined(
    rpc_url: String,
    game_id: u64,
    tx: oneshot::Sender<Result<Pubkey, String>>,
) {
    let program_id: solana_sdk::pubkey::Pubkey = SOLANA_PROGRAM_ID.parse().unwrap_or_default();

    crate::core::net_task::spawn_detached("lobby", move || {
        let _ = tx.send(poll_opponent_joined(rpc_url, program_id, game_id));
    });
}

pub fn spawn_join_game(
    rpc_url: String,
    wallet_pubkey: Pubkey,
    game_id: u64,
    tx: oneshot::Sender<Result<u64, String>>,
) {
    crate::core::net_task::spawn_detached("lobby", move || {
        // Joining any on-chain game requires the wager eligibility checks.
        let result = crate::multiplayer::network::vps::identity::require_wager_eligibility(
            &wallet_pubkey.to_string(),
        )
        .and_then(|()| {
            set_up_game(
                &rpc_url,
                wallet_pubkey,
                game_id,
                crate::multiplayer::network::vps::GameSetup::Join,
                "Joining game",
            )
        });
        if result.is_ok() {
            crate::multiplayer::solana::wager_recovery::record(game_id);
        }
        let _ = tx.send(result.map(|()| game_id));
    });
}

/// Polls until an opponent joins the game; blocks, so it runs on its own thread.
pub(super) fn poll_opponent_joined(
    rpc_url: String,
    program_id: solana_sdk::pubkey::Pubkey,
    game_id: u64,
) -> Result<Pubkey, String> {
    use std::time::{Duration, Instant};
    const POLL_INTERVAL: Duration = Duration::from_secs(3);
    const TIMEOUT: Duration = Duration::from_secs(300);
    const BLACK_OFFSET: usize = 8 + 8 + 32; // disc + game_id + white pubkey

    let rpc = solana_client::rpc_client::RpcClient::new_with_commitment(
        rpc_url,
        CommitmentConfig::confirmed(),
    );
    let game_pda = solana_sdk::pubkey::Pubkey::find_program_address(
        &[GAME_SEED, &game_id.to_le_bytes()],
        &program_id,
    )
    .0;

    let start = Instant::now();
    loop {
        if start.elapsed() > TIMEOUT {
            return Err("Timed out waiting for opponent (5 min)".to_string());
        }

        match rpc.get_account_data(&game_pda) {
            Ok(data) if data.len() >= BLACK_OFFSET + 32 => {
                let black_bytes = &data[BLACK_OFFSET..BLACK_OFFSET + 32];
                let default_bytes = [0u8; 32];
                if black_bytes != default_bytes {
                    return Pubkey::try_from(black_bytes).map_err(|e| format!("black: {e}"));
                }
            }
            Ok(_) => {}
            Err(e) => {
                return Err(format!("poll RPC: {}", e));
            }
        }

        // This runs on its own background thread, so a blocking sleep is fine.
        std::thread::sleep(POLL_INTERVAL);
    }
}

pub(super) async fn async_poll_game_start(game_id: u64) -> Result<(), String> {
    use std::time::{Duration, Instant};
    const POLL_INTERVAL: Duration = Duration::from_secs(2);
    const TIMEOUT: Duration = Duration::from_secs(600);

    let target = game_id.to_string();
    let start = Instant::now();
    loop {
        if start.elapsed() > TIMEOUT {
            return Err("Timed out waiting for the host to start (10 min)".to_string());
        }

        match crate::multiplayer::vps_client::p2p_list_games() {
            Ok(games) => {
                if games
                    .iter()
                    .any(|g| g.game_id == target && g.status == "InProgress")
                {
                    return Ok(());
                }
            }
            Err(e) => warn!("[LOBBY] poll for host start failed: {}", e),
        }

        std::thread::sleep(POLL_INTERVAL);
    }
}

pub(super) async fn async_lookup_game(
    rpc_url: String,
    program_id: solana_sdk::pubkey::Pubkey,
    game_id: u64,
) -> Result<(u64, u64, Pubkey), String> {
    let game_pda = solana_sdk::pubkey::Pubkey::find_program_address(
        &[GAME_SEED, &game_id.to_le_bytes()],
        &program_id,
    )
    .0;

    let rpc = RpcClient::new_with_commitment(rpc_url, CommitmentConfig::confirmed());
    let data = rpc
        .get_account_data(&game_pda)
        .map_err(|e| format!("get_account: {}", e))?;

    // Borsh Game status offset: discriminator(8) + game_id(8) + white(32) + black(32) = 80.
    const STATUS_OFFSET: usize = 8 + 8 + 32 + 32;
    if data.len() < STATUS_OFFSET + 1 {
        return Err("Account data too short for status".to_string());
    }
    let status_byte = data[STATUS_OFFSET];
    // GameStatus (Borsh discriminant order — see state/game.rs):
    // 0=Pending 1=WaitingForOpponent 2=Active 3=Inactive 4=Disputed
    // 5=Finished 6=Settled 7=Expired 8=Cancelled
    if status_byte != 1 {
        let label = match status_byte {
            0 => "pending",
            2 => "already full (Active)",
            3 => "Inactive",
            4 => "Disputed",
            5 => "Finished",
            6 => "Settled",
            7 => "Expired",
            8 => "Cancelled",
            _ => "unknown status",
        };
        return Err(format!(
            "Game {} is not available to join: {}",
            game_id, label
        ));
    }

    // Keep WAGER_OFFSET aligned with the on-chain wager_amount_offset_is_212 test.
    const WAGER_OFFSET: usize = 8 + 212;
    if data.len() < WAGER_OFFSET + 8 {
        return Err("Account data too short to read wager_amount".to_string());
    }
    let stake_units = u64::from_le_bytes(
        data[WAGER_OFFSET..WAGER_OFFSET + 8]
            .try_into()
            .map_err(|_| "slice error")?,
    );
    // white, the host: after the discriminator and game_id.
    let host = Pubkey::try_from(&data[16..48]).map_err(|e| format!("host: {e}"))?;
    Ok((stake_units, game_id, host))
}
