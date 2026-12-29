use super::*;

#[derive(bevy::prelude::Resource, Debug, Clone)]
pub struct GlobalSessionActive {
    pub session_pubkey: String,
}

#[derive(bevy::prelude::Resource)]
pub struct GlobalSessionCheckPending {
    pub rx: crossbeam_channel::Receiver<Option<String>>,
}

pub fn verify_global_session_on_menu_enter(
    solana_state: Option<bevy::prelude::Res<SolanaIntegrationState>>,
    mut commands: bevy::prelude::Commands,
) {
    let wallet = match solana_state.as_ref().and_then(|s| s.wallet_pubkey) {
        Some(pk) => pk.to_string(),
        None => return,
    };

    // Remove stale resource immediately so the banner shows "checking" state.
    commands.remove_resource::<GlobalSessionActive>();

    let (tx, rx) = crossbeam_channel::bounded::<Option<String>>(1);
    commands.insert_resource(GlobalSessionCheckPending { rx });

    crate::core::net_task::spawn_detached("systems", move || {
        use crate::multiplayer::vps_client;
        match vps_client::verify_global_session(&wallet) {
            Ok(Some(session_pubkey)) => {
                info!(
                    "[GLOBAL_SESSION] VPS confirmed active session {} for {}",
                    session_pubkey, wallet
                );
                let _ = tx.send(Some(session_pubkey));
            }
            Ok(None) => {
                info!(
                    "[GLOBAL_SESSION] No active global session on VPS for {}",
                    wallet
                );
                let _ = tx.send(None);
            }
            Err(e) => {
                warn!("[GLOBAL_SESSION] Verify failed for {}: {e}", wallet);
                let _ = tx.send(None);
            }
        }
    });
}

pub fn poll_global_session_result(
    mut commands: bevy::prelude::Commands,
    pending: Option<bevy::prelude::ResMut<GlobalSessionCheckPending>>,
) {
    let Some(pending) = pending else { return };
    match pending.rx.try_recv() {
        Ok(Some(session_pubkey)) => {
            commands.insert_resource(GlobalSessionActive { session_pubkey });
            commands.remove_resource::<GlobalSessionCheckPending>();
        }
        Ok(None) => {
            commands.remove_resource::<GlobalSessionCheckPending>();
        }
        Err(crossbeam_channel::TryRecvError::Empty) => {}
        Err(_) => {
            commands.remove_resource::<GlobalSessionCheckPending>();
        }
    }
}

pub(crate) enum GlobalSessionRegisterOutcome {
    Confirmed,
    ConfirmedMismatch,
    Transient,
}

#[derive(bevy::prelude::Resource)]
pub struct GlobalSessionRegisterPending {
    pub(super) rx: crossbeam_channel::Receiver<GlobalSessionRegisterOutcome>,
}

pub fn poll_global_session_register_result(
    mut solana_state: ResMut<SolanaIntegrationState>,
    pending: Option<Res<GlobalSessionRegisterPending>>,
    mut commands: Commands,
) {
    let Some(pending) = pending else { return };
    match pending.rx.try_recv() {
        Ok(GlobalSessionRegisterOutcome::ConfirmedMismatch) => {
            warn!(
                "[GLOBAL_SESSION] Backend confirmed the local session key doesn't match on-chain — clearing it"
            );
            if let Some(wallet) = solana_state.wallet_pubkey {
                crate::multiplayer::network::vps::emit_client_event(
                    crate::multiplayer::network::vps::ClientEvent::new(
                        "solana_global_session_register_failed",
                    )
                    .wallet(wallet)
                    .session_kind("global")
                    .reason("backend confirmed key mismatch"),
                );
            }
            solana_state.global_session_active = false;
            solana_state.global_session_keypair = None;
            commands.remove_resource::<GlobalSessionRegisterPending>();
        }
        Ok(GlobalSessionRegisterOutcome::Confirmed | GlobalSessionRegisterOutcome::Transient) => {
            commands.remove_resource::<GlobalSessionRegisterPending>();
        }
        Err(crossbeam_channel::TryRecvError::Empty) => {}
        Err(_) => {
            commands.remove_resource::<GlobalSessionRegisterPending>();
        }
    }
}

pub(super) fn register_global_session_with_backend(
    wallet_pubkey: Pubkey,
    keypair_bytes: [u8; 64],
) -> GlobalSessionRegisterOutcome {
    let secret_b58 = bs58::encode(keypair_bytes).into_string();
    let url = format!(
        "{}/api/global-session/register",
        crate::multiplayer::network::vps::vps_base()
    );
    let body = serde_json::json!({
        "wallet_pubkey": wallet_pubkey.to_string(),
        "session_secret_key_b58": secret_b58,
    });
    match reqwest::blocking::Client::new()
        .post(&url)
        .json(&body)
        .send()
    {
        Ok(resp) if resp.status().is_success() => {
            info!("[GLOBAL_SESSION] Registered session key with backend");
            GlobalSessionRegisterOutcome::Confirmed
        }
        Ok(resp)
            if resp.status() == reqwest::StatusCode::FORBIDDEN
                || resp.status() == reqwest::StatusCode::BAD_GATEWAY =>
        {
            warn!(
                "[GLOBAL_SESSION] Backend rejected registration ({}) — key does not match on-chain state",
                resp.status()
            );
            GlobalSessionRegisterOutcome::ConfirmedMismatch
        }
        Ok(resp) => {
            warn!(
                "[GLOBAL_SESSION] Backend registration returned {} — finalize/undelegate/settlement won't work for this wallet until it's retried",
                resp.status()
            );
            GlobalSessionRegisterOutcome::Transient
        }
        Err(e) => {
            warn!("[GLOBAL_SESSION] Backend registration failed: {e}");
            GlobalSessionRegisterOutcome::Transient
        }
    }
}
