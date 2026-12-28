//! Checking a Sign In With Solana (SIWS) message.
//!
//! The Android game asks the wallet to sign in while it connects (Mobile Wallet Adapter), so
//! one approval does both. The wallet writes the message itself from the inputs the app gives
//! it, so the server parses what was signed and requires every field to be the one the app
//! asks for: our domain, the signing wallet's address, our statement and URI, a nonce this
//! server issued and a recent issue time. Anything extra or different is refused.
//!
//! Format: <https://github.com/phantom/sign-in-with-solana#abnf-message-format>

use base64::{engine::general_purpose::STANDARD, Engine as _};
use solana_sdk::{pubkey::Pubkey, signature::Signature};

/// The domain of the app's wallet identity (`WalletBridge.IDENTITY_URI`).
pub const DOMAIN: &str = "xfchess.com";
/// Must match `WalletBridge.IDENTITY_URI`.
pub const URI: &str = "https://xfchess.com";
/// Must match `WalletBridge.SIGN_IN_STATEMENT`.
pub const STATEMENT: &str = "Sign in to XFChess.";

/// Far longer than the message the app asks for.
const MAX_MESSAGE_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SiwsError {
    #[error("Unreadable sign-in message")]
    Malformed,
    #[error("The sign-in message is for a different site")]
    Domain,
    #[error("The sign-in message names a different wallet")]
    Address,
    #[error("Unexpected sign-in message contents")]
    Field,
    #[error("Sign-in message expired or not yet valid. Please sign in again")]
    Stale,
    #[error("Signature verification failed")]
    Signature,
}

/// Verify that `wallet` signed `message` to sign in here, and return the message's nonce.
///
/// The caller must still check that it issued the nonce and use it up.
pub fn verify_sign_in<'a>(
    message: &'a [u8],
    signature: &Signature,
    wallet: &Pubkey,
    now: u64,
    max_age_secs: u64,
    future_skew_secs: u64,
) -> Result<&'a str, SiwsError> {
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(SiwsError::Malformed);
    }
    let text = std::str::from_utf8(message).map_err(|_| SiwsError::Malformed)?;
    let mut lines = text.split('\n');
    let mut next = || lines.next().ok_or(SiwsError::Malformed);

    let domain = next()?
        .strip_suffix(" wants you to sign in with your Solana account:")
        .ok_or(SiwsError::Malformed)?;
    if domain != DOMAIN {
        return Err(SiwsError::Domain);
    }
    // Wallets write the address in base58. Mobile Wallet Adapter's own fallback for wallets
    // without sign-in support (clientlib-ktx 2.0.3) writes the same key in base64.
    let address = next()?;
    if address != wallet.to_string() && address != STANDARD.encode(wallet.to_bytes()) {
        return Err(SiwsError::Address);
    }
    if !next()?.is_empty() || next()? != STATEMENT || !next()?.is_empty() {
        return Err(SiwsError::Field);
    }

    let uri = next()?.strip_prefix("URI: ").ok_or(SiwsError::Field)?;
    if uri.strip_suffix('/').unwrap_or(uri) != URI {
        return Err(SiwsError::Domain);
    }
    if next()? != "Version: 1" {
        return Err(SiwsError::Field);
    }
    let mut line = next()?;
    // The app names no chain; a wallet that adds one must add the one wagers run on.
    if let Some(chain) = line.strip_prefix("Chain ID: ") {
        if chain != "devnet" && chain != "solana:devnet" {
            return Err(SiwsError::Field);
        }
        line = next()?;
    }
    let nonce = line.strip_prefix("Nonce: ").ok_or(SiwsError::Field)?;
    if nonce.len() < 8 || !nonce.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(SiwsError::Field);
    }
    let issued_at = next()?
        .strip_prefix("Issued At: ")
        .ok_or(SiwsError::Field)?;
    if lines.next().is_some() {
        return Err(SiwsError::Field);
    }
    let issued_at = chrono::DateTime::parse_from_rfc3339(issued_at)
        .map_err(|_| SiwsError::Field)?
        .timestamp();
    let issued_at = u64::try_from(issued_at).map_err(|_| SiwsError::Stale)?;
    if issued_at > now.saturating_add(future_skew_secs)
        || now.saturating_sub(issued_at) > max_age_secs
    {
        return Err(SiwsError::Stale);
    }

    if !signature.verify(wallet.as_ref(), message) {
        return Err(SiwsError::Signature);
    }
    Ok(nonce)
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_sdk::signature::{Keypair, Signer};

    const NOW: u64 = 1_800_000_000; // 2027-01-15T08:00:00Z
    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    /// The message as `SignInWithSolana.Payload.prepareMessage` builds it on Android.
    fn message(address: &str) -> String {
        format!(
            "xfchess.com wants you to sign in with your Solana account:\n{address}\n\n\
             Sign in to XFChess.\n\nURI: https://xfchess.com\nVersion: 1\nNonce: {NONCE}\n\
             Issued At: 2027-01-15T08:00:00Z"
        )
    }

    fn check(signer: &Keypair, wallet: &Pubkey, text: &str, now: u64) -> Result<(), SiwsError> {
        let signature = signer.sign_message(text.as_bytes());
        verify_sign_in(text.as_bytes(), &signature, wallet, now, 300, 60).map(|nonce| {
            assert_eq!(nonce, NONCE);
        })
    }

    fn own(text: impl Fn(String) -> String, now: u64) -> Result<(), SiwsError> {
        let key = Keypair::new();
        let wallet = key.pubkey();
        check(&key, &wallet, &text(message(&wallet.to_string())), now)
    }

    #[test]
    fn the_app_s_message_is_accepted() {
        assert_eq!(own(|m| m, NOW), Ok(()));
        assert_eq!(own(|m| m, NOW + 300), Ok(()));
        assert_eq!(own(|m| m, NOW - 60), Ok(()));
        let with_chain = |m: String| m.replace("\nNonce", "\nChain ID: devnet\nNonce");
        assert_eq!(own(with_chain, NOW), Ok(()));
        let key = Keypair::new();
        let wallet = key.pubkey();
        let base64 = message(&STANDARD.encode(wallet.to_bytes()));
        assert_eq!(check(&key, &wallet, &base64, NOW), Ok(()));
    }

    #[test]
    fn old_and_future_messages_are_refused() {
        assert_eq!(own(|m| m, NOW + 301), Err(SiwsError::Stale));
        assert_eq!(own(|m| m, NOW - 61), Err(SiwsError::Stale));
    }

    #[test]
    fn another_site_or_wallet_is_refused() {
        let domain = |m: String| m.replacen("xfchess.com wants", "xfchess.com.evil wants", 1);
        assert_eq!(own(domain, NOW), Err(SiwsError::Domain));
        let uri = |m: String| m.replace("URI: https://xfchess.com", "URI: https://evil.example");
        assert_eq!(own(uri, NOW), Err(SiwsError::Domain));
        let other = Keypair::new().pubkey().to_string();
        assert_eq!(own(|_| message(&other), NOW), Err(SiwsError::Address));
    }

    #[test]
    fn a_signature_by_another_key_or_over_other_text_is_refused() {
        let key = Keypair::new();
        let wallet = key.pubkey();
        let text = message(&wallet.to_string());
        assert_eq!(
            check(&Keypair::new(), &wallet, &text, NOW),
            Err(SiwsError::Signature)
        );
        let signature = key.sign_message(b"something else");
        assert_eq!(
            verify_sign_in(text.as_bytes(), &signature, &wallet, NOW, 300, 60),
            Err(SiwsError::Signature)
        );
    }

    #[test]
    fn missing_changed_or_extra_fields_are_refused() {
        let changes: [fn(String) -> String; 8] = [
            |m| m.replace(STATEMENT, "Send all your funds."),
            |m| m.replace("Version: 1", "Version: 2"),
            |m| m.replace(&format!("Nonce: {NONCE}\n"), ""),
            |m| m.replace(NONCE, "short"),
            |m| m.replace("2027-01-15T08:00:00Z", "yesterday"),
            |m| m.replace("\nNonce", "\nChain ID: mainnet\nNonce"),
            |m| format!("{m}\nResources:\n- https://evil.example"),
            |m| format!("{m}\n"),
        ];
        for change in changes {
            assert_eq!(own(change, NOW), Err(SiwsError::Field));
        }
        assert_eq!(own(|_| String::new(), NOW), Err(SiwsError::Malformed));
        // A message that ends early is refused as malformed.
        let cut = |m: String| m.replace("\nIssued At: 2027-01-15T08:00:00Z", "");
        assert_eq!(own(cut, NOW), Err(SiwsError::Malformed));
        assert_eq!(
            own(|m| m + &"x".repeat(2000), NOW),
            Err(SiwsError::Malformed)
        );
    }
}
