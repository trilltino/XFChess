//! Asks the backend whether the signed-in wallet gets the cosmetic Seeker badge.
//! The backend does the checking; any failure here just means no badge.

use super::*;

/// Picks up a token moving in or out of the wallet during a long session.
const REFRESH_SECS: f32 = 15.0 * 60.0;

#[derive(Default)]
pub(super) struct SeekerBadgeFetch {
    token: Option<String>,
    rx: Option<crossbeam_channel::Receiver<bool>>,
    age_secs: f32,
}

pub(super) fn sync_seeker_badge(
    mut fetch: Local<SeekerBadgeFetch>,
    mut identity: ResMut<PlayerIdentity>,
    time: Res<Time>,
) {
    fetch.age_secs += time.delta_secs();
    let new_login = fetch.token != identity.jwt_token;
    if new_login {
        // Never carry one wallet's badge over to another sign-in.
        fetch.token = identity.jwt_token.clone();
        fetch.rx = None;
        if identity.seeker_owner {
            identity.seeker_owner = false;
        }
    }

    if let Some(Ok(seeker)) = fetch.rx.as_ref().map(|rx| rx.try_recv()) {
        fetch.rx = None;
        identity.seeker_owner = seeker;
    }

    if !new_login && fetch.age_secs < REFRESH_SECS {
        return;
    }
    let Some(token) = fetch.token.clone() else {
        return;
    };
    fetch.age_secs = 0.0;
    let (tx, rx) = crossbeam_channel::bounded(1);
    fetch.rx = Some(rx);
    crate::core::net_task::spawn_detached("main_menu", move || {
        let _ = tx.send(fetch_seeker_badge(&token));
    });
}

fn fetch_seeker_badge(token: &str) -> bool {
    let base = crate::multiplayer::network::vps::vps_base();
    reqwest::blocking::Client::builder()
        // Longer than the backend's own wait on the chain.
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .and_then(|client| {
            client
                .get(format!("{base}/api/auth/seeker-badge"))
                .header("Authorization", format!("Bearer {token}"))
                .send()?
                .error_for_status()?
                .json::<serde_json::Value>()
        })
        .is_ok_and(|reply| reply["seeker"].as_bool() == Some(true))
}
