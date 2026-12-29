use crate::signing::solana;
use crate::signing::AppState;
use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use borsh::BorshDeserialize;
use serde::{Deserialize, Serialize};
use solana_sdk::{pubkey::Pubkey, signature::Signature};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;
use xfchess_client_compat::prelude::*;

static PASSWORD_WORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

async fn hash_password(password: String) -> Result<String, (StatusCode, String)> {
    let permit = PASSWORD_WORK.acquire().await.map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Password service unavailable".into(),
        )
    })?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        use argon2::{
            password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
            Argon2,
        };
        Argon2::default()
            .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
            .map(|hash| hash.to_string())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Password service failed".into(),
        )
    })?
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Password service failed".into(),
        )
    })
}

async fn verify_password(password: String, hash: String) -> Result<(), (StatusCode, String)> {
    let permit = PASSWORD_WORK.acquire().await.map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Password service unavailable".into(),
        )
    })?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        use argon2::{password_hash::PasswordHash, Argon2, PasswordVerifier};
        let hash = PasswordHash::new(&hash).map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Invalid stored password hash".to_string(),
            )
        })?;
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .map_err(|_| {
                (
                    StatusCode::UNAUTHORIZED,
                    "Invalid email or password".to_string(),
                )
            })
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Password service failed".into(),
        )
    })?
}

const AUTH_SIG_MAX_AGE_SECS: u64 = 300; // 5 minutes
const AUTH_SIG_FUTURE_SKEW_SECS: u64 = 60;

fn verify_wallet_sig(
    wallet: &str,
    signature: &str,
    action: &str,
    timestamp: u64,
) -> Result<Pubkey, (StatusCode, String)> {
    // Reject stale or far-future timestamps before doing crypto work.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if timestamp > now.saturating_add(AUTH_SIG_FUTURE_SKEW_SECS)
        || now.saturating_sub(timestamp) > AUTH_SIG_MAX_AGE_SECS
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Signature timestamp expired or invalid — re-sign with a current timestamp".to_string(),
        ));
    }

    let pk = Pubkey::from_str(wallet).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid wallet address".to_string(),
        )
    })?;
    let sig = Signature::from_str(signature).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid signature format".to_string(),
        )
    })?;
    let msg = format!("xfchess:{}:{}", action, timestamp);
    if !sig.verify(pk.as_ref(), msg.as_bytes()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Signature verification failed".to_string(),
        ));
    }
    Ok(pk)
}

pub(crate) async fn authed_wallet(
    state: &AppState,
    headers: &axum::http::HeaderMap,
) -> Result<String, (StatusCode, String)> {
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(crate::signing::auth::extract_bearer)
        .ok_or((
            StatusCode::UNAUTHORIZED,
            "Missing Authorization header".to_string(),
        ))?;

    let claims = state.jwt.verify(token).map_err(|_| {
        (
            StatusCode::UNAUTHORIZED,
            "Invalid or expired token".to_string(),
        )
    })?;

    if state
        .store
        .token_is_revoked(&claims.sub, claims.iat)
        .await
        .map_err(|error| {
            tracing::error!("Revocation lookup failed: {error}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Authentication temporarily unavailable".to_string(),
            )
        })?
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Token revoked — please log in again".to_string(),
        ));
    }

    Ok(claims.sub)
}

pub(crate) async fn require_caller_owns_wallet(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    claimed_wallet: &str,
) -> Result<String, (StatusCode, String)> {
    let wallet = authed_wallet(state, headers).await?;
    if wallet != claimed_wallet {
        return Err((
            StatusCode::FORBIDDEN,
            format!(
                "Authenticated wallet {wallet} does not match the wallet this request claims to act on ('{claimed_wallet}')"
            ),
        ));
    }
    Ok(wallet)
}

pub fn auth_routes() -> Router<AppState> {
    Router::new()
        .route("/logout", post(logout))
        .route("/register", post(register))
        .route("/register-email", post(register_email))
        .route("/login", post(login))
        .route("/login-email", post(login_email))
        .route("/link-wallet", post(link_wallet))
        .route("/me", get(me))
        .route("/seeker-badge", get(seeker_badge))
        .route("/add-email", post(add_email))
        .route("/sync-profile", post(sync_profile))
        .route("/init-profile-tx", post(init_profile_tx))
        .route(
            "/init-profile-sponsored-tx",
            post(init_profile_sponsored_tx),
        )
        .route("/broadcast-tx", post(broadcast_tx))
        .route("/username", axum::routing::patch(set_username))
        .route("/check-username/{username}", get(check_username))
        .route("/check-wallet/{wallet}", get(check_wallet))
        .route("/delete", post(delete_account))
        .route("/siws-challenge", post(siws_challenge))
        .route("/siws-verify", post(siws_verify))
        .route("/siws-signin-challenge", post(siws_signin_challenge))
        .route("/siws-signin", post(siws_signin))
        .route("/privy-login", post(privy_login))
}

const SOCIAL_SIGNUP_HOURLY_CAP: i64 = 200;

#[derive(Deserialize)]
struct PrivyLoginReq {
    privy_token: String,
    wallet: String,
    signature: String,
    timestamp: u64,
    username: Option<String>,
    email: Option<String>,
    login_method: Option<String>,
}

const KNOWN_LOGIN_METHODS: &[&str] = &["google", "email", "apple", "discord", "github", "twitter"];

async fn privy_login(
    State(state): State<AppState>,
    Json(req): Json<PrivyLoginReq>,
) -> Result<Json<AuthResp>, (StatusCode, String)> {
    use crate::signing::privy;

    // Server-side half of the kill switch: with PRIVY_APP_ID unset this route
    // behaves as if it does not exist.
    if !privy::is_configured() {
        return Err((
            StatusCode::NOT_FOUND,
            "Social login is not enabled on this server".to_string(),
        ));
    }

    // 1. Wallet signature — the authority. Same helper, same replay window as
    //    every other wallet route; a Privy wallet is an ordinary ed25519 keypair.
    verify_wallet_sig(&req.wallet, &req.signature, "login", req.timestamp)?;

    let claims = privy::verify_access_token(&req.privy_token)
        .await
        .map_err(|e| match e {
            privy::PrivyError::Jwks(msg) => {
                tracing::error!("[Privy] JWKS unavailable, refusing login: {msg}");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Could not verify social sign-in right now. Please try again.".to_string(),
                )
            }
            other => (StatusCode::UNAUTHORIZED, other.to_string()),
        })?;

    let provider = "privy";
    let subject = claims.sub.clone();
    // Absence is fine — the D3 email guard simply does not apply to an account
    // that has no email on file.
    let email_owned = req
        .email
        .as_ref()
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty());
    let email = email_owned.as_deref();

    let bound = state.store.find_wallet_by_social(provider, &subject).await;

    if let Some(bound_wallet) = bound {
        // A linked credential cannot change wallets; KYC and session history remain
        // bound to the original wallet.
        if bound_wallet != req.wallet {
            return Err((
                StatusCode::CONFLICT,
                "This social account is already linked to a different wallet and cannot be \
                 re-linked automatically. Contact support if you need to change it."
                    .to_string(),
            ));
        }
    } else {
        if let Some(addr) = email {
            if let Some(other) = state
                .store
                .find_wallet_by_social_email(provider, addr)
                .await
            {
                if other != req.wallet {
                    let handle = state
                        .store
                        .find_user_by_wallet(&other)
                        .await
                        .map(|u| u.1)
                        .unwrap_or_else(|| "an existing account".to_string());
                    return Err((
                        StatusCode::CONFLICT,
                        format!(
                            "This email is already linked to {handle}. Sign in with that wallet, \
                             then link this account from Settings."
                        ),
                    ));
                }
            }
        }

        let hour_ago = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
            - 3600;
        if state.store.count_social_identities_since(hour_ago).await >= SOCIAL_SIGNUP_HOURLY_CAP {
            tracing::warn!("[Privy] hourly social signup cap reached, refusing new binding");
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                "Too many new accounts right now. Please try again shortly.".to_string(),
            ));
        }
    }

    // 5. Ensure the XFChess account exists. A Privy user is a first-class wallet
    //    user — same table, same columns, no second tier (plan D2).
    let username = match state.store.find_user_by_wallet(&req.wallet).await {
        Some(user) => user.1,
        None => {
            let desired = req
                .username
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| req.wallet.chars().take(8).collect());
            if state.store.username_taken(&desired).await {
                return Err((StatusCode::CONFLICT, "Username already taken".to_string()));
            }
            state
                .store
                .create_wallet_user(&req.wallet, &desired, email)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            desired
        }
    };

    let login_method = req
        .login_method
        .as_deref()
        .map(str::trim)
        .filter(|m| KNOWN_LOGIN_METHODS.contains(m))
        .unwrap_or("unknown");
    state
        .store
        .upsert_social_identity(provider, &subject, &req.wallet, login_method, email, true)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let token = state
        .jwt
        .issue(&req.wallet)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!(
        "[Auth] Privy login: wallet={} subject={}",
        req.wallet, subject
    );
    Ok(Json(AuthResp {
        token,
        username,
        wallet: req.wallet,
    }))
}

#[derive(Serialize)]
pub struct AuthResp {
    pub token: String,
    pub username: String,
    pub wallet: String,
}

#[derive(Deserialize)]
struct RegisterReq {
    wallet: String,
    signature: String,
    timestamp: u64,
    username: String,
    email: Option<String>,
}

async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterReq>,
) -> Result<Json<AuthResp>, (StatusCode, String)> {
    verify_wallet_sig(&req.wallet, &req.signature, "register", req.timestamp)?;

    if state.store.find_user_by_wallet(&req.wallet).await.is_some() {
        return Err((
            StatusCode::CONFLICT,
            "Wallet already registered".to_string(),
        ));
    }
    if state.store.username_taken(&req.username).await {
        return Err((StatusCode::CONFLICT, "Username already taken".to_string()));
    }

    state
        .store
        .create_wallet_user(&req.wallet, &req.username, req.email.as_deref())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let token = state
        .jwt
        .issue(&req.wallet)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[Auth] Registered wallet: {}", req.wallet);
    Ok(Json(AuthResp {
        token,
        username: req.username,
        wallet: req.wallet,
    }))
}

#[derive(Deserialize)]
pub struct LoginReq {
    pub wallet: String,
    pub signature: String,
    pub timestamp: u64,
}

async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginReq>,
) -> Result<Json<AuthResp>, (StatusCode, String)> {
    verify_wallet_sig(&req.wallet, &req.signature, "login", req.timestamp)?;

    let user = state.store.find_user_by_wallet(&req.wallet).await.ok_or((
        StatusCode::UNAUTHORIZED,
        "Wallet not registered. Please create an account first.".to_string(),
    ))?;

    let token = state
        .jwt
        .issue(&req.wallet)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[Auth] Login: {}", req.wallet);
    Ok(Json(AuthResp {
        token,
        username: user.1,
        wallet: req.wallet,
    }))
}

#[derive(Deserialize)]
struct RegisterEmailReq {
    email: String,
    password: String,
    username: String,
}

async fn register_email(
    State(state): State<AppState>,
    Json(req): Json<RegisterEmailReq>,
) -> Result<Json<AuthResp>, (StatusCode, String)> {
    if state.store.find_user_by_email(&req.email).await.is_some() {
        return Err((StatusCode::CONFLICT, "Email already registered".to_string()));
    }
    if state.store.username_taken(&req.username).await {
        return Err((StatusCode::CONFLICT, "Username already taken".to_string()));
    }

    let password_hash = hash_password(req.password).await?;

    state
        .store
        .register_with_email(&req.email, &req.username, &password_hash)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let token = state
        .jwt
        .issue(&format!("email:{}", req.email))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[Auth] Registered email user: {}", req.email);
    Ok(Json(AuthResp {
        token,
        username: req.username,
        wallet: "".to_string(),
    }))
}

#[derive(Deserialize)]
struct LoginEmailReq {
    email: String,
    password: String,
}

async fn login_email(
    State(state): State<AppState>,
    Json(req): Json<LoginEmailReq>,
) -> Result<Json<AuthResp>, (StatusCode, String)> {
    let user = state.store.find_user_by_email(&req.email).await.ok_or((
        StatusCode::UNAUTHORIZED,
        "Invalid email or password".to_string(),
    ))?;

    let stored_hash = user.4.ok_or((
        StatusCode::UNAUTHORIZED,
        "This account does not have a password. Please login with wallet.".to_string(),
    ))?;

    verify_password(req.password, stored_hash).await?;

    let identity = if !user.0.is_empty() {
        user.0.clone()
    } else {
        format!("email:{}", req.email)
    };

    let token = state
        .jwt
        .issue(&identity)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[Auth] Login email: {}", req.email);
    Ok(Json(AuthResp {
        token,
        username: user.1,
        wallet: user.0,
    }))
}

#[derive(Deserialize)]
struct LinkWalletReq {
    email: String,
    password: String,
    wallet: String,
    signature: String,
    timestamp: u64,
}

async fn link_wallet(
    State(state): State<AppState>,
    Json(req): Json<LinkWalletReq>,
) -> Result<Json<()>, (StatusCode, String)> {
    // 1. Verify Wallet Signature
    verify_wallet_sig(&req.wallet, &req.signature, "link", req.timestamp)?;

    let user = state.store.find_user_by_email(&req.email).await.ok_or((
        StatusCode::UNAUTHORIZED,
        "Invalid email or password".to_string(),
    ))?;

    let stored_hash = user.4.ok_or((
        StatusCode::BAD_REQUEST,
        "Account has no password".to_string(),
    ))?;
    verify_password(req.password, stored_hash).await?;

    // Allow the first wallet link or an idempotent relink to the same wallet.
    // Changing an existing identity requires an explicit migration of its history.
    if !user.0.is_empty() && user.0 != req.wallet {
        return Err((
            StatusCode::CONFLICT,
            "This account is already linked to a different wallet and cannot be re-linked \
             automatically. Contact support if you need to change the linked wallet."
                .to_string(),
        ));
    }

    state
        .store
        .link_wallet(&req.email, &req.wallet)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[Auth] Linked wallet {} to email {}", req.wallet, req.email);
    Ok(Json(()))
}

#[derive(Serialize)]
struct MeResp {
    wallet: String,
    username: String,
    email: Option<String>,
    kyc_status: String,
    wallet_linked: bool,
    can_wager: bool,
    has_onchain_profile: bool,
    elo: u32,
    country: String,
    lichess_blitz: u32,
    lichess_verified: bool,
    login_methods: Vec<String>,
    is_embedded_wallet: bool,
}

async fn me(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<MeResp>, (StatusCode, String)> {
    let wallet = authed_wallet(&state, &headers).await?;

    let user = state
        .store
        .find_user_by_wallet(&wallet)
        .await
        .ok_or((StatusCode::UNAUTHORIZED, "Account not found".to_string()))?;

    let wallet_linked = !user.0.is_empty();

    // Compute can_wager: wallet linked + vault KYC record + CACF ok.
    let vault = crate::signing::storage::vault::VaultStore::new(
        (*state.vault_pool).clone(),
        state.store.pool(),
    );
    let has_kyc = vault.has_kyc(&user.0).await;
    let kyc_country = vault.get_kyc(&user.0).await.map(|r| r.country);
    let cacf_ok = match &kyc_country {
        Some(c) => vault.cacf_can_wager(&user.0, c).await,
        None => true,
    };
    // Devnet bypass mirrors kyc.rs::user_status — see is_devnet() doc comment.
    let can_wager = state.config.is_devnet() || (wallet_linked && has_kyc && cacf_ok);

    // Check whether an on-chain PlayerProfile PDA exists for this wallet.
    let has_onchain_profile = if wallet_linked {
        let rpc = std::sync::Arc::clone(&state.solana_rpc);
        let wallet_pk = wallet.clone();
        let program_id = state.program_id;
        tokio::task::spawn_blocking(move || {
            use std::str::FromStr;
            let pubkey = solana_sdk::pubkey::Pubkey::from_str(&wallet_pk).ok()?;
            let (profile_pda, _) = solana_sdk::pubkey::Pubkey::find_program_address(
                &[b"profile", pubkey.as_ref()],
                &program_id,
            );
            rpc.get_account(&profile_pda).ok().map(|_| true)
        })
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
    } else {
        false
    };

    // Convert on-chain centiscale ELO (120000 = 1200) to display units; missing profiles are nonfatal.
    let cached_elo = state.elo_cache.get_elo(&wallet).await.ok();
    let elo = cached_elo
        .as_ref()
        .map(|e| (e.elo_rating / 100.0).round() as u32)
        .unwrap_or(0);
    let lichess_blitz = cached_elo.as_ref().map(|e| e.lichess_blitz).unwrap_or(0);
    let lichess_verified = cached_elo
        .as_ref()
        .map(|e| e.lichess_verified)
        .unwrap_or(false);
    let country = kyc_country.unwrap_or_default();

    // Social-credential metadata. Presentational only — `can_wager` above is
    // deliberately computed without reference to either of these.
    let login_methods = state.store.social_login_methods(&wallet).await;
    let is_embedded_wallet = state.store.wallet_is_embedded(&wallet).await;

    Ok(Json(MeResp {
        wallet: user.0,
        username: user.1,
        email: user.2,
        kyc_status: user.3,
        wallet_linked,
        can_wager,
        has_onchain_profile,
        lichess_blitz,
        lichess_verified,
        elo,
        country,
        login_methods,
        is_embedded_wallet,
    }))
}

/// The cosmetic Seeker owner badge for the signed-in wallet. Takes no wallet argument:
/// only the one proven at sign-in is checked.
async fn seeker_badge(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let wallet = authed_wallet(&state, &headers).await?;
    let seeker = crate::signing::seeker_badge::has_badge(
        &state.store.pool(),
        state.config.solana_mainnet_rpc_url.as_deref(),
        &wallet,
    )
    .await;
    Ok(Json(serde_json::json!({ "seeker": seeker })))
}

#[derive(Deserialize)]
struct AddEmailReq {
    email: String,
}

async fn add_email(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<AddEmailReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let wallet = authed_wallet(&state, &headers).await?;
    let email = req.email.trim().to_lowercase();
    if !super::mailer::valid_email(&email) {
        return Err((
            StatusCode::BAD_REQUEST,
            "Enter a valid email address".to_string(),
        ));
    }

    state
        .store
        .find_user_by_wallet(&wallet)
        .await
        .ok_or((StatusCode::UNAUTHORIZED, "Account not found".to_string()))?;

    // Saving the address this wallet already has is a no-op, so a form that
    // is retried after a later step failed does not trip over itself.
    if let Some(owner) = state.store.find_user_by_email(&email).await {
        if owner.0 != wallet {
            return Err((StatusCode::CONFLICT, "Email already in use".to_string()));
        }
    }

    state
        .store
        .set_email(&wallet, &email)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[Auth] Added email {} to wallet {}", email, wallet);
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(borsh::BorshDeserialize)]
struct ProfileOnChain {
    pub _authority: [u8; 32],
    pub _country: String,
    pub _wins: u32,
    pub _losses: u32,
    pub _draws: u32,
    pub _games_played: u32,
    pub _elo_rating: f64,
    pub _rd: f64,
    pub _volatility: f64,
    pub _last_played: i64,
    pub _win_streak: u32,
    pub _best_streak: u32,
    pub _tournament_wins: u32,
    pub _ranked_games: u32,
    pub _total_wagered: u64,
    pub _total_won: u64,
    pub _created_at: i64,
    pub _last_game_at: i64,
    pub _date_of_birth: i64,
    pub _is_verified: bool,
    pub _annual_wins_gbp: u64,
    pub _annual_wins_brl: u64,
    pub _annual_wins_cad: u64,
    pub _annual_wins_eur: u64,
    pub username: String,
    pub username_set: bool,
    pub _lichess_username: String,
    pub _lichess_verified: bool,
    pub _lichess_blitz: u32,
    pub _lichess_rapid: u32,
    pub _lichess_bullet: u32,
    pub _lichess_last_sync: i64,
    pub _external_elo_source: u8,
    pub _seeded_from_external: bool,
    pub _elo_bullet: f64,
    pub _elo_blitz: f64,
    pub _elo_rapid: f64,
}

async fn fetch_onchain_profile(
    state: &AppState,
    wallet: &str,
) -> Result<Option<ProfileOnChain>, (StatusCode, String)> {
    let wallet_pk = Pubkey::from_str(wallet).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid wallet in token".to_string(),
        )
    })?;
    let program_id = Pubkey::from_str(&state.config.program_id).map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Invalid PROGRAM_ID config".to_string(),
        )
    })?;
    let (profile_pda, _) = solana_sdk::pubkey::Pubkey::find_program_address(
        &[b"profile", wallet_pk.as_ref()],
        &program_id,
    );

    let rpc =
        solana_client::nonblocking::rpc_client::RpcClient::new(state.config.solana_rpc_url.clone());
    let account = match rpc.get_account(&profile_pda).await {
        Ok(account) => account,
        Err(_) => return Ok(None),
    };

    if account.data.len() < 9 {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "Account data too short".to_string(),
        ));
    }
    // Deserialize fields while tolerating Anchor allocation padding; try_from_slice
    // rejects the unused tail reserved by INIT_SPACE.
    let profile = ProfileOnChain::deserialize(&mut &account.data[8..]).map_err(|e| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            // Older PlayerProfile allocations may be shorter than this field layout;
            // report their length when deserialization reaches EOF.
            format!(
                "Failed to decode profile ({} bytes): {e}",
                account.data.len()
            ),
        )
    })?;
    Ok(Some(profile))
}

async fn sync_profile(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let wallet = authed_wallet(&state, &headers).await?;
    let wallet = &wallet;

    let Some(profile) = fetch_onchain_profile(&state, wallet).await? else {
        return Ok(Json(serde_json::json!({
            "has_profile": false,
            "username_set": false,
            "is_verified": false,
            "username": null,
        })));
    };

    // If a username is set, mirror it into SQLite as the canonical value.
    if profile.username_set && !profile.username.is_empty() {
        state
            .store
            .update_username(wallet, &profile.username)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        info!(
            "[Auth] Synced on-chain username '{}' for {}",
            profile.username, wallet
        );
    }

    Ok(Json(serde_json::json!({
        "has_profile": true,
        "username_set": profile.username_set && !profile.username.is_empty(),
        "is_verified": profile._is_verified,
        "username": if profile.username_set && !profile.username.is_empty() {
            Some(profile.username)
        } else {
            None
        },
    })))
}

#[derive(Deserialize)]
struct InitProfileTxReq {
    username: String,
    country: String,
    date_of_birth: i64,
}

#[derive(Serialize)]
struct InitProfileTxResp {
    tx_b64: String,
    profile_pda: String,
}

// init_profile uses about 21k compute units on devnet; the limit leaves room for
// the PDA bump searches, which vary by wallet and name.
const INIT_PROFILE_CU_LIMIT: u32 = 100_000;

// Phantom adds its own priority-fee instructions to a transaction that has no
// signatures and no compute-budget instructions, even through signTransaction.
// That changes the message the popup asked it to sign, so the popup's check
// refuses the result. Declaring the budget up front leaves the wallet nothing
// to add.
fn wallet_signed_instructions(
    ix: solana_sdk::instruction::Instruction,
    compute_unit_limit: u32,
) -> [solana_sdk::instruction::Instruction; 3] {
    use solana_compute_budget_interface::ComputeBudgetInstruction;
    [
        ComputeBudgetInstruction::set_compute_unit_limit(compute_unit_limit),
        ComputeBudgetInstruction::set_compute_unit_price(0),
        ix,
    ]
}

async fn init_profile_tx(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<InitProfileTxReq>,
) -> Result<Json<InitProfileTxResp>, (StatusCode, String)> {
    use base64::engine::general_purpose;
    use base64::Engine as _;
    use solana_sdk::{
        instruction::{AccountMeta, Instruction},
        transaction::Transaction,
    };
    use solana_system_interface::program as system_program;

    // Validate JWT → wallet pubkey
    let wallet = authed_wallet(&state, &headers).await?;
    let wallet_pk = Pubkey::from_str(&wallet).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid wallet in token".to_string(),
        )
    })?;

    // Validate inputs
    if req.username.len() < 3 || req.username.len() > 20 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Username must be 3–20 chars".to_string(),
        ));
    }
    let min_dob = chrono::Utc::now().timestamp() - 567_648_000; // 18 years
    if req.date_of_birth <= 0 || req.date_of_birth > min_dob {
        return Err((StatusCode::BAD_REQUEST, "Must be 18+ years old".to_string()));
    }

    let program_id = state.program_id;

    // Derive PDAs
    let (profile_pda, _) =
        Pubkey::find_program_address(&[b"profile", wallet_pk.as_ref()], &program_id);
    let (username_record_pda, _) =
        Pubkey::find_program_address(&[b"username", req.username.as_bytes()], &program_id);

    // Build instruction data: discriminator + borsh(username, country, date_of_birth)
    // Borsh string: 4-byte LE length prefix + UTF-8 bytes
    // Borsh i64: 8-byte LE
    let discriminator: [u8; 8] = [0xd2, 0xa2, 0xd4, 0x5f, 0x5f, 0xba, 0x59, 0x77];
    let mut data = Vec::with_capacity(64);
    data.extend_from_slice(&discriminator);
    let un_bytes = req.username.as_bytes();
    data.extend_from_slice(&(un_bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(un_bytes);
    let co_bytes = req.country.as_bytes();
    data.extend_from_slice(&(co_bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(co_bytes);
    data.extend_from_slice(&req.date_of_birth.to_le_bytes());

    let accounts = vec![
        AccountMeta::new(profile_pda, false),
        AccountMeta::new(username_record_pda, false),
        AccountMeta::new(wallet_pk, true),
        AccountMeta::new_readonly(system_program::id(), false),
    ];

    let ix = Instruction {
        program_id,
        accounts,
        data,
    };

    // Use a finalized blockhash so wallet extensions can validate it on their cluster.
    let rpc = std::sync::Arc::clone(&state.solana_rpc);
    let recent_blockhash =
        tokio::task::spawn_blocking(move || solana::wallet_signable_blockhash(&rpc))
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("RPC blockhash: {e}")))?;

    let tx = Transaction::new_unsigned(solana_sdk::message::Message::new_with_blockhash(
        &wallet_signed_instructions(ix, INIT_PROFILE_CU_LIMIT),
        Some(&wallet_pk),
        &recent_blockhash,
    ));
    let tx_bytes = bincode::serialize(&tx)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("serialize: {e}")))?;
    let tx_b64 = general_purpose::STANDARD.encode(&tx_bytes);

    info!(
        "[Auth] Built init_profile_tx for {} username={}",
        wallet_pk, req.username
    );
    Ok(Json(InitProfileTxResp {
        tx_b64,
        profile_pda: profile_pda.to_string(),
    }))
}

#[derive(Serialize)]
struct InitProfileSponsoredResp {
    tx_b64: String,
    profile_pda: String,
}

async fn init_profile_sponsored_tx(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<InitProfileTxReq>,
) -> Result<Json<InitProfileSponsoredResp>, (StatusCode, String)> {
    use base64::engine::general_purpose;
    use base64::Engine as _;
    use solana_sdk::{
        instruction::{AccountMeta, Instruction},
        message::Message,
        signature::Signer as _,
        transaction::Transaction,
    };
    use solana_system_interface::{instruction as system_instruction, program as system_program};

    let wallet = authed_wallet(&state, &headers).await?;
    let wallet_pk = Pubkey::from_str(&wallet).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid wallet in token".to_string(),
        )
    })?;

    // Use active kyc_records. Devnet bypasses this gate; mainnet requires KYC.
    let vault = crate::signing::storage::vault::VaultStore::new(
        (*state.vault_pool).clone(),
        state.store.pool(),
    );
    if !state.config.is_devnet() && !vault.has_kyc(&wallet).await {
        return Err((
            StatusCode::FORBIDDEN,
            "KYC verification required before creating an on-chain profile. Submit KYC via /api/kyc/submit first.".to_string(),
        ));
    }

    if state.store.profile_sponsored_at(&wallet).await.is_some() {
        return Err((
            StatusCode::CONFLICT,
            "This account has already received a sponsored profile creation.".to_string(),
        ));
    }

    // Validate inputs (same rules as init_profile_tx)
    if req.username.len() < 3 || req.username.len() > 20 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Username must be 3–20 chars".to_string(),
        ));
    }
    let min_dob = chrono::Utc::now().timestamp() - 567_648_000; // 18 years
    if req.date_of_birth <= 0 || req.date_of_birth > min_dob {
        return Err((StatusCode::BAD_REQUEST, "Must be 18+ years old".to_string()));
    }

    let program_id = state.program_id;
    let (profile_pda, _) =
        Pubkey::find_program_address(&[b"profile", wallet_pk.as_ref()], &program_id);
    let (username_record_pda, _) =
        Pubkey::find_program_address(&[b"username", req.username.as_bytes()], &program_id);

    let discriminator: [u8; 8] = [0xd2, 0xa2, 0xd4, 0x5f, 0x5f, 0xba, 0x59, 0x77];
    let mut data = Vec::with_capacity(64);
    data.extend_from_slice(&discriminator);
    let un_bytes = req.username.as_bytes();
    data.extend_from_slice(&(un_bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(un_bytes);
    let co_bytes = req.country.as_bytes();
    data.extend_from_slice(&(co_bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(co_bytes);
    data.extend_from_slice(&req.date_of_birth.to_le_bytes());

    let accounts = vec![
        AccountMeta::new(profile_pda, false),
        AccountMeta::new(username_record_pda, false),
        AccountMeta::new(wallet_pk, true),
        AccountMeta::new_readonly(system_program::id(), false),
    ];
    let init_ix = Instruction {
        program_id,
        accounts,
        data,
    };

    // Keep rent sizes aligned with the program: PlayerProfile is 8 + INIT_SPACE
    // (281 bytes); UsernameRecord is 8 + LEN (48 bytes, already including a discriminator).
    const PROFILE_SPACE: usize = 8 + 281;
    const USERNAME_RECORD_SPACE: usize = 8 + 48;

    let rpc = std::sync::Arc::clone(&state.solana_rpc);
    let (rent_lamports, recent_blockhash) = tokio::task::spawn_blocking(move || {
        let profile_rent = rpc
            .get_minimum_balance_for_rent_exemption(PROFILE_SPACE)
            .map_err(|e| e.to_string())?;
        let username_rent = rpc
            .get_minimum_balance_for_rent_exemption(USERNAME_RECORD_SPACE)
            .map_err(|e| e.to_string())?;
        // Finalized: the player's wallet extension has to recognise this as a
        // devnet blockhash before it will sign — see `wallet_signable_blockhash`.
        let blockhash = solana::wallet_signable_blockhash(&rpc).map_err(|e| e.to_string())?;
        Ok::<_, String>((profile_rent + username_rent, blockhash))
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_GATEWAY, format!("RPC error: {e}")))?;

    let fee_payer = state.feepayer.next();
    let transfer_ix = system_instruction::transfer(&fee_payer.pubkey(), &wallet_pk, rent_lamports);

    let message = Message::new(&[transfer_ix, init_ix], Some(&fee_payer.pubkey()));
    let mut transaction = Transaction::new_unsigned(message);
    transaction
        .try_partial_sign(&[fee_payer], recent_blockhash)
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("partial sign: {e}"),
            )
        })?;

    let tx_bytes = bincode::serialize(&transaction)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("serialize: {e}")))?;
    let tx_b64 = general_purpose::STANDARD.encode(&tx_bytes);

    let now = chrono::Utc::now().timestamp();
    if let Err(e) = state.store.mark_profile_sponsored(&wallet, now).await {
        tracing::warn!(
            "[Auth] Failed to record profile sponsorship for {}: {}",
            wallet,
            e
        );
    }

    info!(
        "[Auth] Built sponsored init_profile_tx for {} username={} rent_lamports={}",
        wallet_pk, req.username, rent_lamports
    );
    Ok(Json(InitProfileSponsoredResp {
        tx_b64,
        profile_pda: profile_pda.to_string(),
    }))
}

#[derive(Deserialize)]
struct BroadcastTxReq {
    tx_b64: String,
}

#[derive(Serialize)]
struct BroadcastTxResp {
    signature: String,
}

async fn broadcast_tx(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<BroadcastTxReq>,
) -> Result<Json<BroadcastTxResp>, (StatusCode, String)> {
    // The relay spends our RPC quota, so it is for signed-in users only.
    authed_wallet(&state, &headers).await?;
    use base64::engine::general_purpose;
    use base64::Engine as _;
    use solana_client::rpc_config::RpcSendTransactionConfig;
    use solana_commitment_config::CommitmentConfig;
    use solana_sdk::transaction::Transaction;

    let tx_bytes = general_purpose::STANDARD
        .decode(&req.tx_b64)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("base64 decode: {e}")))?;

    let tx: Transaction = bincode::deserialize(&tx_bytes)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("deserialize tx: {e}")))?;

    let rpc = std::sync::Arc::clone(&state.solana_rpc);
    let sig = tokio::task::spawn_blocking(move || {
        rpc.send_sdk_and_confirm_transaction_with_spinner_and_config(
            &tx,
            CommitmentConfig::confirmed(),
            RpcSendTransactionConfig {
                skip_preflight: false,
                ..Default::default()
            },
        )
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_GATEWAY, format!("RPC broadcast: {e}")))?;

    info!("[Auth] Broadcast tx: {sig}");
    Ok(Json(BroadcastTxResp {
        signature: sig.to_string(),
    }))
}

#[derive(Deserialize)]
struct SetUsernameReq {
    username: String,
}

async fn set_username(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<SetUsernameReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let wallet = authed_wallet(&state, &headers).await?;

    if req.username.len() < 3 || req.username.len() > 20 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Username must be 3-20 characters".to_string(),
        ));
    }

    if let Some(onchain) = fetch_onchain_profile(&state, &wallet).await? {
        if onchain.username_set && !onchain.username.is_empty() {
            return Err((
                StatusCode::CONFLICT,
                "On-chain username is already set — update it via the on-chain profile flow \
                 (re-submit init_profile with the new name) instead of this off-chain-only route."
                    .to_string(),
            ));
        }
    }

    if state.store.username_taken(&req.username).await {
        return Err((StatusCode::CONFLICT, "Username already taken".to_string()));
    }

    state
        .store
        .update_username(&wallet, &req.username)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!(
        "[Auth] Username updated to '{}' for {}",
        req.username, wallet
    );
    Ok(Json(serde_json::json!({ "username": req.username })))
}

async fn logout(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let wallet = authed_wallet(&state, &headers).await?;
    let now = chrono::Utc::now().timestamp();
    state
        .store
        .revoke_tokens_before(&wallet, now)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    info!("[Auth] Logout — revoked tokens for {}", wallet);
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn check_username(
    State(state): State<AppState>,
    axum::extract::Path(username): axum::extract::Path<String>,
) -> Json<serde_json::Value> {
    let taken = state.store.username_taken(&username).await;
    Json(serde_json::json!({ "taken": taken }))
}

async fn check_wallet(
    State(state): State<AppState>,
    axum::extract::Path(wallet): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let user = state.store.find_user_by_wallet(&wallet).await;
    if let Some(user) = user {
        Ok(Json(
            serde_json::json!({ "registered": true, "username": user.1 }),
        ))
    } else {
        Err((StatusCode::NOT_FOUND, "Wallet not registered".to_string()))
    }
}

#[derive(Deserialize)]
struct DeleteReq {
    wallet: String,
    signature: String,
    timestamp: u64,
    reason: Option<String>,
}

async fn delete_account(
    State(state): State<AppState>,
    Json(req): Json<DeleteReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_wallet_sig(&req.wallet, &req.signature, "delete", req.timestamp)?;

    state
        .store
        .find_user_by_wallet(&req.wallet)
        .await
        .ok_or((StatusCode::NOT_FOUND, "Wallet not registered".to_string()))?;

    state
        .store
        .erase_user(&req.wallet)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let vault = crate::signing::storage::vault::VaultStore::new(
        (*state.vault_pool).clone(),
        state.store.pool(),
    );
    let _ = vault.erase_kyc(&req.wallet).await;
    let _ = vault
        .log_deletion_request(&req.wallet, None, req.reason.as_deref())
        .await;
    let _ = vault.complete_deletion_request(&req.wallet).await;
    vault.write_audit(&req.wallet, "account_deleted").await;

    info!("[Auth] GDPR erasure: {}", req.wallet);
    Ok(Json(
        serde_json::json!({ "ok": true, "message": "Account and KYC data erased." }),
    ))
}

// SIWS: issue a nonce, sign xfchess:siws:<nonce>, then verify for a JWT.
// Nonces are single-use and expire after five minutes.

#[derive(Deserialize)]
struct SiwsChallengeReq {
    wallet: String,
}

#[derive(Deserialize)]
struct SiwsVerifyReq {
    wallet: String,
    signature: String,
    nonce: String,
}

async fn siws_challenge(
    State(state): State<AppState>,
    Json(req): Json<SiwsChallengeReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    Pubkey::from_str(&req.wallet).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid wallet address".to_string(),
        )
    })?;

    let nonce = uuid::Uuid::new_v4().to_string();
    let expires_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        + 300; // 5 minutes

    state
        .siws_nonces
        .lock()
        .await
        .insert(nonce.clone(), (req.wallet.clone(), expires_at));

    info!("[SIWS] challenge issued for {}", req.wallet);
    Ok(Json(serde_json::json!({ "nonce": nonce })))
}

async fn siws_verify(
    State(state): State<AppState>,
    Json(req): Json<SiwsVerifyReq>,
) -> Result<Json<AuthResp>, (StatusCode, String)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    // Validate and consume the nonce
    let (nonce_wallet, expires_at) = {
        let mut map = state.siws_nonces.lock().await;
        map.remove(&req.nonce).ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                "Unknown or already-used nonce".to_string(),
            )
        })?
    };

    if now > expires_at {
        return Err((StatusCode::UNAUTHORIZED, "Nonce expired".to_string()));
    }
    if nonce_wallet != req.wallet {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Wallet mismatch for nonce".to_string(),
        ));
    }

    // Verify signature over `xfchess:siws:<nonce>`
    let pk = Pubkey::from_str(&req.wallet).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid wallet address".to_string(),
        )
    })?;
    let sig = Signature::from_str(&req.signature).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid signature format".to_string(),
        )
    })?;
    let msg = format!("xfchess:siws:{}", req.nonce);
    if !sig.verify(pk.as_ref(), msg.as_bytes()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Signature verification failed".to_string(),
        ));
    }

    // Ensure account exists (auto-create if first time)
    let username = if let Some(user) = state.store.find_user_by_wallet(&req.wallet).await {
        user.1
    } else {
        let default_username = req.wallet[..8.min(req.wallet.len())].to_string();
        let _ = state
            .store
            .create_wallet_user(&req.wallet, &default_username, None)
            .await;
        default_username
    };

    let token = state
        .jwt
        .issue(&req.wallet)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[SIWS] verified + JWT issued for {}", req.wallet);
    Ok(Json(AuthResp {
        token,
        username,
        wallet: req.wallet,
    }))
}

// Sign In With Solana: the wallet signs while it connects, so the nonce is issued before the
// wallet is known. The message rules are in `signing::siws`.

/// Unused sign-in nonces the server keeps at once; they also expire after five minutes.
const SIGN_IN_NONCE_CAP: usize = 10_000;

fn sign_in_nonce_key(nonce: &str) -> String {
    format!("signin:{nonce}")
}

#[derive(Serialize)]
struct SiwsSignInChallengeResp {
    nonce: String,
    issued_at: String,
}

async fn siws_signin_challenge(
    State(state): State<AppState>,
) -> Result<Json<SiwsSignInChallengeResp>, (StatusCode, String)> {
    let now = chrono::Utc::now();
    let now_secs = u64::try_from(now.timestamp()).unwrap_or(0);
    let nonce = uuid::Uuid::new_v4().simple().to_string();

    let mut nonces = state.siws_nonces.lock().await;
    if nonces.len() >= SIGN_IN_NONCE_CAP {
        nonces.retain(|_, (_, expires_at)| *expires_at > now_secs);
        if nonces.len() >= SIGN_IN_NONCE_CAP {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                "Too many sign-ins right now. Please try again shortly.".to_string(),
            ));
        }
    }
    nonces.insert(
        sign_in_nonce_key(&nonce),
        (String::new(), now_secs + AUTH_SIG_MAX_AGE_SECS),
    );

    Ok(Json(SiwsSignInChallengeResp {
        nonce,
        issued_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    }))
}

#[derive(Deserialize)]
struct SiwsSignInReq {
    wallet: String,
    /// The signed SIWS message, base64.
    message: String,
    /// The wallet's signature over it, base58.
    signature: String,
}

/// Log in, or register on first use, with a signed SIWS message.
async fn siws_signin(
    State(state): State<AppState>,
    Json(req): Json<SiwsSignInReq>,
) -> Result<Json<AuthResp>, (StatusCode, String)> {
    use base64::Engine as _;
    let bad = |what: &str| (StatusCode::BAD_REQUEST, what.to_string());
    let wallet = Pubkey::from_str(&req.wallet).map_err(|_| bad("Invalid wallet address"))?;
    let signature =
        Signature::from_str(&req.signature).map_err(|_| bad("Invalid signature format"))?;
    let message = base64::engine::general_purpose::STANDARD
        .decode(&req.message)
        .map_err(|_| bad("Invalid message encoding"))?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let nonce = crate::signing::siws::verify_sign_in(
        &message,
        &signature,
        &wallet,
        now,
        AUTH_SIG_MAX_AGE_SECS,
        AUTH_SIG_FUTURE_SKEW_SECS,
    )
    .map_err(|error| (StatusCode::UNAUTHORIZED, error.to_string()))?;

    // Used up only by a message that passed every check, and only once.
    let expires_at = state
        .siws_nonces
        .lock()
        .await
        .remove(&sign_in_nonce_key(nonce))
        .map(|(_, expires_at)| expires_at)
        .ok_or((
            StatusCode::UNAUTHORIZED,
            "Unknown or already-used nonce".to_string(),
        ))?;
    if now > expires_at {
        return Err((StatusCode::UNAUTHORIZED, "Nonce expired".to_string()));
    }

    // The canonical base58 form, as every account is keyed.
    let wallet = wallet.to_string();
    let username = match state.store.find_user_by_wallet(&wallet).await {
        Some(user) => user.1,
        None => {
            let username: String = wallet.chars().take(8).collect();
            if state.store.username_taken(&username).await {
                return Err((StatusCode::CONFLICT, "Username already taken".to_string()));
            }
            state
                .store
                .create_wallet_user(&wallet, &username, None)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            username
        }
    };

    let token = state
        .jwt
        .issue(&wallet)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    info!("[SIWS] signed in {}", wallet);
    Ok(Json(AuthResp {
        token,
        username,
        wallet,
    }))
}

#[cfg(test)]
mod profile_decode_tests {
    use super::{hash_password, verify_password, ProfileOnChain, StatusCode};
    use anyhow::Context as _;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use borsh::BorshDeserialize;

    const REAL_PROFILE_B64: &str = "UuJjV6SCtVAsepYl9NwToT6BbL/CZ8gRg2700PZfdsZA9JatrWSSmQIAAABHQgIAAAABAAAAAAAAAAMAAAAAAAAAAEz9QAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAlriBagAAAAAAAAAAAAAAAIDUTj4AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAwAAAHZhbAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

    #[tokio::test]
    async fn password_work_preserves_hash_and_rejection_behavior() -> anyhow::Result<()> {
        let hash = hash_password("correct password".into())
            .await
            .map_err(|(_, message)| anyhow::anyhow!(message))?;
        assert!(verify_password("correct password".into(), hash.clone())
            .await
            .is_ok());
        assert!(matches!(
            verify_password("wrong password".into(), hash).await,
            Err((StatusCode::UNAUTHORIZED, _))
        ));
        Ok(())
    }

    #[test]
    fn decodes_a_real_padded_devnet_profile() -> anyhow::Result<()> {
        let data = STANDARD
            .decode(REAL_PROFILE_B64)
            .context("test setup failed")?;
        let mut rest = &data[8..];
        let profile = ProfileOnChain::deserialize(&mut rest)
            .context("real on-chain profile must decode past its zero padding")?;

        assert_eq!(profile.username, "val");
        assert!(profile.username_set);
        assert!(
            !rest.is_empty(),
            "fixture should still have trailing padding — otherwise it isn't \
             exercising the leftover-bytes case"
        );
        assert!(
            ProfileOnChain::try_from_slice(&data[8..]).is_err(),
            "strict decoding must still reject the padding — if this ever \
             passes, Anchor stopped over-allocating and the guard is moot"
        );
        Ok(())
    }

    #[test]
    fn wallet_signed_profile_tx_declares_its_compute_budget() {
        let program_id = solana_sdk::pubkey::Pubkey::new_unique();
        let ix = solana_sdk::instruction::Instruction {
            program_id,
            accounts: vec![],
            data: vec![1, 2, 3],
        };
        let built = super::wallet_signed_instructions(ix.clone(), super::INIT_PROFILE_CU_LIMIT);

        // Phantom leaves a transaction alone only when it already carries
        // compute-budget instructions, so both must come before the program call.
        let budget = solana_compute_budget_interface::ID;
        assert_eq!(built[0].program_id, budget);
        assert_eq!(built[1].program_id, budget);
        assert_eq!(built[2], ix);
    }
}
