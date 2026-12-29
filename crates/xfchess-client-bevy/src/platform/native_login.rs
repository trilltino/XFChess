//! Signing in with a native wallet (Android).
//!
//! An installed wallet app is asked to Sign In With Solana while it connects, so
//! one approval does both: the backend issues a nonce, the wallet signs a message
//! carrying it, and the backend checks it and returns the login token.
//!
//! Otherwise (Privy, or a wallet or server without sign-in) it is the exchange the
//! desktop wallet window makes, done by the game itself: connect the wallet, ask
//! the backend whether the wallet has an account, sign `xfchess:login:<ts>` or
//! `xfchess:register:<ts>`, and keep the login token the backend returns. A Privy
//! embedded wallet signs the message without a prompt, an installed wallet app
//! shows one.

use super::native_wallet::{self, WalletError, WalletOp, WalletReply};
use super::wallet_session::{self, WalletProvider, WalletSession};
use xfchess_client_network::backend;

/// Where a sign-in started from the connect overlay has got to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ConnectProgress {
    #[default]
    Idle,
    Working(&'static str),
    Failed(String),
    /// No installed app answers wallet requests: offer to install one.
    NoWalletApp,
    Done,
}

/// An in-game form the desktop shows in its wallet popup instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    /// Choose a handle and create the on-chain profile.
    Profile,
    /// Add the email a wager needs.
    Email,
}

static PROGRESS: parking_lot::Mutex<ConnectProgress> =
    parking_lot::const_mutex(ConnectProgress::Idle);
static PRIVY_AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static CONNECT_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ONBOARDING: parking_lot::Mutex<Option<OnboardingStep>> = parking_lot::const_mutex(None);

/// Ask the menu to show the wallet chooser (from code with no access to the menu state).
pub fn request_connect() {
    if matches!(
        progress(),
        ConnectProgress::Failed(_) | ConnectProgress::NoWalletApp
    ) {
        reset_progress();
    }
    CONNECT_REQUESTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a connect was requested since the last call.
pub fn take_connect_request() -> bool {
    CONNECT_REQUESTED.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Ask the menu to show an onboarding form.
pub fn open_onboarding(step: OnboardingStep) {
    *ONBOARDING.lock() = Some(step);
}

/// The onboarding form requested since the last call, if any.
pub fn take_onboarding() -> Option<OnboardingStep> {
    ONBOARDING.lock().take()
}

pub fn progress() -> ConnectProgress {
    PROGRESS.lock().clone()
}

pub fn reset_progress() {
    *PROGRESS.lock() = ConnectProgress::Idle;
}

fn set_progress(progress: ConnectProgress) {
    *PROGRESS.lock() = progress;
}

/// Whether this build offers "Continue with Google" (it needs a Privy app id).
pub fn privy_available() -> bool {
    *PRIVY_AVAILABLE.get_or_init(|| {
        matches!(
            native_wallet::request(WalletOp::Available, WalletProvider::Privy, &[]),
            Ok(WalletReply::Bytes(bytes)) if bytes.first() == Some(&1)
        )
    })
}

/// Start signing in with `provider` in the background; follow it with [`progress`].
pub fn start(provider: WalletProvider) {
    if matches!(progress(), ConnectProgress::Working(_)) {
        return;
    }
    set_progress(ConnectProgress::Working("Waiting for your wallet…"));
    crate::core::net_task::spawn_detached("wallet-connect", move || {
        match connect_and_login(provider) {
            Ok(session) => {
                bevy::log::info!(
                    provider = provider.as_str(),
                    wallet = %session.pubkey,
                    "Signed in with a native wallet"
                );
                set_progress(ConnectProgress::Done);
            }
            Err(ConnectFailure::NoWalletApp) => {
                bevy::log::warn!(provider = provider.as_str(), "No wallet app is installed");
                set_progress(ConnectProgress::NoWalletApp);
            }
            Err(ConnectFailure::Other(error)) => {
                bevy::log::warn!(%error, provider = provider.as_str(), "Native wallet sign-in failed");
                set_progress(ConnectProgress::Failed(error));
            }
        }
    });
}

/// Forget the wallet: tell it to drop the authorization, then delete the saved session.
pub fn disconnect() {
    let Some(session) = wallet_session::load() else {
        return;
    };
    wallet_session::clear();
    reset_progress();
    crate::core::net_task::spawn_detached("wallet-disconnect", move || {
        if let Err(error) = native_wallet::request(WalletOp::Disconnect, session.provider, &[]) {
            bevy::log::info!(%error, "Wallet disconnect was not acknowledged");
        }
    });
}

#[derive(serde::Deserialize)]
struct ConnectReply {
    pubkey: String,
}

#[derive(serde::Deserialize)]
struct AuthResponse {
    token: String,
    username: String,
    wallet: String,
}

/// Why a sign-in stopped.
#[derive(Debug)]
enum ConnectFailure {
    NoWalletApp,
    Other(String),
}

impl From<String> for ConnectFailure {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl From<WalletError> for ConnectFailure {
    fn from(error: WalletError) -> Self {
        match error {
            WalletError::NoWallet => Self::NoWalletApp,
            other => Self::Other(other.to_string()),
        }
    }
}

#[derive(serde::Deserialize)]
struct SignInChallenge {
    nonce: String,
    issued_at: String,
}

#[derive(serde::Deserialize)]
struct SignInReply {
    pubkey: String,
    message: String,
    signature: String,
}

/// How a one-approval sign-in ended, when it did not fail outright.
enum SignIn {
    Done(WalletSession),
    /// Use the two-step exchange instead, with the wallet's address if it is connected.
    TwoStep(Option<String>),
}

fn connect_and_login(provider: WalletProvider) -> Result<WalletSession, ConnectFailure> {
    let connected = match provider {
        WalletProvider::Mwa => match sign_in(provider)? {
            SignIn::Done(session) => return Ok(session),
            SignIn::TwoStep(connected) => connected,
        },
        WalletProvider::Privy => None,
    };
    two_step_login(provider, connected)
}

/// Connect and Sign In With Solana in one wallet approval.
fn sign_in(provider: WalletProvider) -> Result<SignIn, ConnectFailure> {
    let base = backend::vps_base();
    let client = backend::client_fast()?;
    // A server without this route, or out of reach, is left to the two-step exchange.
    let challenge = client
        .post(format!("{base}/api/auth/siws-signin-challenge"))
        .send()
        .ok()
        .filter(|resp| resp.status().is_success())
        .and_then(|resp| resp.json::<SignInChallenge>().ok());
    let Some(challenge) = challenge else {
        return Ok(SignIn::TwoStep(None));
    };

    set_progress(ConnectProgress::Working(
        "Approve the sign-in in your wallet…",
    ));
    let request = serde_json::json!({
        "nonce": challenge.nonce,
        "issuedAt": challenge.issued_at,
    });
    let reply =
        match native_wallet::request(WalletOp::SignIn, provider, request.to_string().as_bytes()) {
            Ok(reply) => reply,
            Err(WalletError::Unsupported(_)) => return Ok(SignIn::TwoStep(None)),
            Err(error) => return Err(error.into()),
        };
    let reply: SignInReply = serde_json::from_slice(&reply.into_bytes())
        .map_err(|e| format!("The wallet sent an unreadable sign-in reply: {e}"))?;
    parse_pubkey(&reply.pubkey)?;

    set_progress(ConnectProgress::Working("Signing in…"));
    let resp = client
        .post(format!("{base}/api/auth/siws-signin"))
        .json(&serde_json::json!({
            "wallet": reply.pubkey,
            "message": reply.message,
            "signature": reply.signature,
        }))
        .send()
        .map_err(|e| format!("Could not reach XFChess: {e}"))?;
    let status = resp.status();
    // A wallet may write the message in a way the server does not take.
    if status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNAUTHORIZED {
        bevy::log::warn!(
            %status,
            detail = %resp.text().unwrap_or_default(),
            "The server refused the wallet's sign-in message"
        );
        return Ok(SignIn::TwoStep(Some(reply.pubkey)));
    }
    finish_login(provider, reply.pubkey, resp).map(SignIn::Done)
}

fn two_step_login(
    provider: WalletProvider,
    connected: Option<String>,
) -> Result<WalletSession, ConnectFailure> {
    let pubkey = match connected {
        Some(pubkey) => pubkey,
        None => {
            let reply = native_wallet::request(WalletOp::Connect, provider, &[])?;
            let reply: ConnectReply = serde_json::from_slice(&reply.into_bytes())
                .map_err(|e| format!("The wallet sent an unreadable connect reply: {e}"))?;
            reply.pubkey
        }
    };
    let key = parse_pubkey(&pubkey)?;

    set_progress(ConnectProgress::Working("Checking your account…"));
    let base = backend::vps_base();
    let client = backend::client_fast()?;
    let registered = match client
        .get(format!("{base}/api/auth/check-wallet/{pubkey}"))
        .send()
    {
        Ok(resp) if resp.status().is_success() => true,
        Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => false,
        Ok(resp) => {
            return Err(format!("Could not check your wallet (HTTP {})", resp.status()).into())
        }
        Err(e) => return Err(format!("Could not reach XFChess: {e}").into()),
    };

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let message = wallet_session::auth_message(registered, timestamp);
    set_progress(ConnectProgress::Working(
        "Approve the sign-in message in your wallet…",
    ));
    let signature = sign_message_with(provider, &key, message.as_bytes())?;

    set_progress(ConnectProgress::Working("Signing in…"));
    let mut body = serde_json::json!({
        "wallet": pubkey,
        "signature": bs58::encode(signature).into_string(),
        "timestamp": timestamp,
    });
    let route = if registered {
        "login"
    } else {
        body["username"] = serde_json::json!(wallet_session::placeholder_username(&pubkey));
        "register"
    };
    let resp = client
        .post(format!("{base}/api/auth/{route}"))
        .json(&body)
        .send()
        .map_err(|e| format!("Could not reach XFChess: {e}"))?;
    finish_login(provider, pubkey, resp)
}

/// Read the server's answer to a sign-in and keep the session it grants.
fn finish_login(
    provider: WalletProvider,
    pubkey: String,
    resp: reqwest::blocking::Response,
) -> Result<WalletSession, ConnectFailure> {
    if !resp.status().is_success() {
        let status = resp.status();
        let detail = resp.text().unwrap_or_default();
        return Err(format!("Sign-in was refused ({status}): {detail}").into());
    }
    let auth: AuthResponse = resp
        .json()
        .map_err(|e| format!("Unreadable sign-in response: {e}"))?;
    if auth.wallet != pubkey {
        return Err("The backend signed in a different wallet"
            .to_string()
            .into());
    }

    let session = WalletSession {
        pubkey,
        provider,
        token: auth.token,
        username: Some(auth.username),
        has_email: None,
    };
    wallet_session::save(&session)?;
    backend::set_auth_token(Some(session.token.clone()));
    Ok(session)
}

fn parse_pubkey(text: &str) -> Result<[u8; 32], String> {
    let bytes = bs58::decode(text)
        .into_vec()
        .map_err(|_| "The wallet returned an invalid address".to_string())?;
    <[u8; 32]>::try_from(bytes.as_slice())
        .map_err(|_| "The wallet returned an invalid address".to_string())
}

/// Have the wallet sign `message` and check the signature really is `key`'s.
pub fn sign_message_with(
    provider: WalletProvider,
    key: &[u8; 32],
    message: &[u8],
) -> Result<[u8; 64], String> {
    let signature = match native_wallet::request(WalletOp::SignMessage, provider, message)? {
        WalletReply::Bytes(bytes) => <[u8; 64]>::try_from(bytes.as_slice())
            .map_err(|_| "The wallet returned a malformed signature".to_string())?,
        WalletReply::Text(text) => wallet_session::decode_signature_text(&text)?,
    };
    verify(key, message, &signature)?;
    Ok(signature)
}

fn verify(key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> Result<(), String> {
    use ed25519_dalek::Verifier;
    let key = ed25519_dalek::VerifyingKey::from_bytes(key)
        .map_err(|_| "The wallet address is not a valid key".to_string())?;
    key.verify(message, &ed25519_dalek::Signature::from_bytes(signature))
        .map_err(|_| "The wallet signed with a different key than it connected".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::Signer;

    #[test]
    fn only_the_connected_key_s_signature_is_accepted() -> Result<(), Box<dyn std::error::Error>> {
        let signer = ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]);
        let other = ed25519_dalek::SigningKey::from_bytes(&[4u8; 32]);
        let key = signer.verifying_key().to_bytes();
        let signature = signer.sign(b"xfchess:login:1").to_bytes();
        assert!(verify(&key, b"xfchess:login:1", &signature).is_ok());
        assert!(verify(&key, b"xfchess:login:2", &signature).is_err());
        let forged = other.sign(b"xfchess:login:1").to_bytes();
        assert!(verify(&key, b"xfchess:login:1", &forged).is_err());
        Ok(())
    }

    #[test]
    fn addresses_must_be_32_byte_base58() {
        assert!(parse_pubkey(&bs58::encode([9u8; 32]).into_string()).is_ok());
        assert!(parse_pubkey(&bs58::encode([9u8; 31]).into_string()).is_err());
        assert!(parse_pubkey("0OIl").is_err());
    }
}
