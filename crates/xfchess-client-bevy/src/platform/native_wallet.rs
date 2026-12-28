//! Requests to a native wallet (Android: Mobile Wallet Adapter or Privy).
//!
//! The game calls `MainActivity.walletRequest(op, provider, payload)` and blocks
//! until the wallet answers. The reply is one status byte, one kind byte (raw
//! bytes or UTF-8 text), then the payload. This module holds that contract so it
//! can be tested on any host; only [`request`] needs Android.

use super::wallet_session::WalletProvider;

/// What the game asks the wallet to do. The numbers are shared with `WalletBridge.kt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalletOp {
    /// Authorize (MWA) or sign in with Google (Privy). Replies with JSON:
    /// `{"pubkey": "<base58>", "email": "<optional>"}`.
    Connect = 1,
    /// Sign the payload bytes as an off-chain message. Replies with the signature.
    SignMessage = 2,
    /// Sign a serialized transaction without sending it. Replies with the signed transaction.
    SignTransaction = 3,
    /// Sign and submit a transaction. MWA replies with the 64-byte signature after the
    /// wallet sends it; Privy replies with the signed transaction for the game to send.
    SignAndSend = 4,
    /// Forget the wallet's authorization (MWA deauthorize, Privy logout).
    Disconnect = 5,
    /// Whether this build can offer the provider at all (Privy needs an app id). Replies
    /// with one byte, 1 or 0.
    Available = 6,
    /// Connect and Sign In With Solana in one approval (MWA). The payload is JSON
    /// `{"nonce", "issuedAt"}`; replies with JSON `{"pubkey", "message", "signature"}`,
    /// the signed message in base64 and the key and signature in base58.
    SignIn = 7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalletError {
    /// The person declined in the wallet.
    Rejected,
    /// No wallet app that speaks Mobile Wallet Adapter is installed.
    NoWallet,
    /// The wallet does not support this request.
    Unsupported(String),
    /// The wallet did not answer in time.
    TimedOut,
    Failed(String),
}

impl std::fmt::Display for WalletError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => f.write_str("Request declined in the wallet"),
            Self::NoWallet => f.write_str(
                "No Solana wallet app found. Install Phantom or Solflare, or continue with Google.",
            ),
            Self::Unsupported(what) => write!(f, "Your wallet does not support this: {what}"),
            Self::TimedOut => f.write_str("The wallet did not answer in time"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

impl From<WalletError> for String {
    fn from(error: WalletError) -> Self {
        error.to_string()
    }
}

/// A successful wallet answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalletReply {
    Bytes(Vec<u8>),
    Text(String),
}

impl WalletReply {
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Bytes(bytes) => bytes,
            Self::Text(text) => text.into_bytes(),
        }
    }
}

const STATUS_OK: u8 = 0;
const STATUS_REJECTED: u8 = 1;
const STATUS_NO_WALLET: u8 = 2;
const STATUS_UNSUPPORTED: u8 = 3;
const STATUS_TIMEOUT: u8 = 5;
const KIND_TEXT: u8 = 1;

pub fn decode_reply(raw: &[u8]) -> Result<WalletReply, WalletError> {
    let [status, kind, payload @ ..] = raw else {
        return Err(WalletError::Failed(
            "The wallet bridge returned an empty reply".into(),
        ));
    };
    let text = || String::from_utf8_lossy(payload).into_owned();
    match *status {
        STATUS_OK if *kind == KIND_TEXT => Ok(WalletReply::Text(text())),
        STATUS_OK => Ok(WalletReply::Bytes(payload.to_vec())),
        STATUS_REJECTED => Err(WalletError::Rejected),
        STATUS_NO_WALLET => Err(WalletError::NoWallet),
        STATUS_UNSUPPORTED => Err(WalletError::Unsupported(text())),
        STATUS_TIMEOUT => Err(WalletError::TimedOut),
        _ => Err(WalletError::Failed(text())),
    }
}

/// Ask the native wallet and wait for its answer. Call it from a background thread:
/// it blocks until the person approves, declines or the request times out.
#[cfg(target_os = "android")]
pub fn request(
    op: WalletOp,
    provider: WalletProvider,
    payload: &[u8],
) -> Result<WalletReply, WalletError> {
    let raw = super::android::wallet_request(op as i32, provider.code(), payload)
        .map_err(WalletError::Failed)?;
    decode_reply(&raw)
}

#[cfg(not(target_os = "android"))]
pub fn request(
    _op: WalletOp,
    _provider: WalletProvider,
    _payload: &[u8],
) -> Result<WalletReply, WalletError> {
    Err(WalletError::Unsupported(
        "native wallets exist only on Android".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_decode_by_status_and_kind() {
        assert_eq!(
            decode_reply(&[0, 0, 1, 2]),
            Ok(WalletReply::Bytes(vec![1, 2]))
        );
        assert_eq!(
            decode_reply(&[0, 1, b'h', b'i']),
            Ok(WalletReply::Text("hi".into()))
        );
        assert_eq!(decode_reply(&[1, 0]), Err(WalletError::Rejected));
        assert_eq!(decode_reply(&[2, 0]), Err(WalletError::NoWallet));
        assert_eq!(
            decode_reply(&[3, 1, b'x']),
            Err(WalletError::Unsupported("x".into()))
        );
        assert_eq!(decode_reply(&[5, 0]), Err(WalletError::TimedOut));
        assert_eq!(
            decode_reply(&[4, 1, b'b', b'a', b'd']),
            Err(WalletError::Failed("bad".into()))
        );
        assert!(decode_reply(&[0]).is_err());
    }

    #[test]
    fn the_op_numbers_match_the_kotlin_side() {
        // WalletBridge.kt switches on these exact values.
        let ops = [
            (WalletOp::Connect, 1),
            (WalletOp::SignMessage, 2),
            (WalletOp::SignTransaction, 3),
            (WalletOp::SignAndSend, 4),
            (WalletOp::Disconnect, 5),
            (WalletOp::Available, 6),
            (WalletOp::SignIn, 7),
        ];
        for (op, code) in ops {
            assert_eq!(op as i32, code);
        }
        assert_eq!(WalletProvider::Mwa.code(), 1);
        assert_eq!(WalletProvider::Privy.code(), 2);
    }
}
