//! The signed-in wallet on hosts without the desktop wallet bridge (Android).
//!
//! On desktop the Tauri bridge owns the wallet, the login token and the account
//! status, and the game polls it. On Android the game owns them itself: a native
//! wallet (Mobile Wallet Adapter or a Privy embedded wallet) signs, and this
//! store keeps what the bridge's `/status` and `/token` would otherwise report.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Which native wallet holds the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WalletProvider {
    /// An installed wallet app (Phantom, Solflare, Seed Vault) over Mobile Wallet Adapter.
    Mwa,
    /// A Privy embedded wallet created by "Continue with Google".
    Privy,
}

impl WalletProvider {
    /// The provider name the poller reports, matching the desktop bridge's values.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mwa => "mwa",
            Self::Privy => "privy",
        }
    }

    /// The integer the Android side uses for this provider.
    pub fn code(self) -> i32 {
        match self {
            Self::Mwa => 1,
            Self::Privy => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletSession {
    pub pubkey: String,
    pub provider: WalletProvider,
    /// The backend login token (JWT).
    pub token: String,
    pub username: Option<String>,
    #[serde(default)]
    pub has_email: Option<bool>,
}

const FILE_NAME: &str = "wallet_session.json";

fn session_path() -> Option<PathBuf> {
    super::paths()
        .config
        .as_ref()
        .map(|dir| dir.join(FILE_NAME))
}

/// The saved session, if there is a readable one.
pub fn load() -> Option<WalletSession> {
    load_from(&session_path()?)
}

pub fn save(session: &WalletSession) -> Result<(), String> {
    let path = session_path().ok_or("No app data directory to save the wallet session in")?;
    save_to(&path, session)
}

/// Forget the session. A missing file is already forgotten.
pub fn clear() {
    if let Some(path) = session_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// Update the saved session in place; does nothing when nobody is signed in.
pub fn update(change: impl FnOnce(&mut WalletSession)) {
    if let Some(mut session) = load() {
        change(&mut session);
        if let Err(error) = save(&session) {
            bevy::log::warn!(%error, "Could not update the saved wallet session");
        }
    }
}

fn load_from(path: &Path) -> Option<WalletSession> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_to(path: &Path, session: &WalletSession) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string(session).map_err(|e| e.to_string())?;
    // Write then rename, so a crash mid-write never leaves half a session behind.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("save {}: {e}", path.display()))
}

/// The message the backend's `/api/auth/login` or `/register` expects to be signed.
pub fn auth_message(registered: bool, timestamp: u64) -> String {
    let action = if registered { "login" } else { "register" };
    format!("xfchess:{action}:{timestamp}")
}

/// The default handle `/register` takes, the same one the desktop wallet window sends.
pub fn placeholder_username(pubkey: &str) -> String {
    pubkey.chars().take(8).collect()
}

/// A signature a wallet returned as text: base64 (Privy) or base58.
pub fn decode_signature_text(text: &str) -> Result<[u8; 64], String> {
    use base64::{engine::general_purpose, Engine as _};
    let text = text.trim();
    let candidates = [
        general_purpose::STANDARD.decode(text).ok(),
        bs58::decode(text).into_vec().ok(),
    ];
    candidates
        .into_iter()
        .flatten()
        .find_map(|bytes| <[u8; 64]>::try_from(bytes.as_slice()).ok())
        .ok_or_else(|| "The wallet returned a signature in an unknown format".to_string())
}

/// A signed transaction a wallet returned as base64 text.
pub fn decode_transaction_text(text: &str) -> Result<Vec<u8>, String> {
    use base64::{engine::general_purpose, Engine as _};
    general_purpose::STANDARD
        .decode(text.trim())
        .map_err(|e| format!("The wallet returned an unreadable transaction: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> WalletSession {
        WalletSession {
            pubkey: "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin".into(),
            provider: WalletProvider::Privy,
            token: "jwt".into(),
            username: Some("Knight".into()),
            has_email: None,
        }
    }

    /// A fresh folder under the system temp dir, removed when dropped.
    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new() -> Self {
            Self(
                std::env::temp_dir().join(format!("xfchess-session-test-{}", uuid::Uuid::new_v4())),
            )
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_saved_session_loads_back_unchanged() -> Result<(), Box<dyn std::error::Error>> {
        let dir = ScratchDir::new();
        let path = dir.path().join("nested").join(FILE_NAME);
        save_to(&path, &session())?;
        assert_eq!(load_from(&path), Some(session()));
        assert!(!path.with_extension("json.tmp").exists());
        Ok(())
    }

    #[test]
    fn a_corrupt_or_missing_session_reads_as_signed_out() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = ScratchDir::new();
        std::fs::create_dir_all(dir.path())?;
        let path = dir.path().join(FILE_NAME);
        assert_eq!(load_from(&path), None);
        std::fs::write(&path, "{not json")?;
        assert_eq!(load_from(&path), None);
        Ok(())
    }

    #[test]
    fn provider_names_match_the_desktop_bridge() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(serde_json::to_string(&WalletProvider::Mwa)?, "\"mwa\"");
        assert_eq!(WalletProvider::Privy.as_str(), "privy");
        Ok(())
    }

    #[test]
    fn auth_messages_match_the_backend() {
        assert_eq!(auth_message(true, 1700000000), "xfchess:login:1700000000");
        assert_eq!(auth_message(false, 5), "xfchess:register:5");
        assert_eq!(placeholder_username("9xQeWvG816bUx9EP"), "9xQeWvG8");
    }

    #[test]
    fn signatures_decode_from_base64_or_base58() -> Result<(), Box<dyn std::error::Error>> {
        use base64::{engine::general_purpose, Engine as _};
        let raw = [7u8; 64];
        assert_eq!(
            decode_signature_text(&general_purpose::STANDARD.encode(raw))?,
            raw
        );
        assert_eq!(
            decode_signature_text(&bs58::encode(raw).into_string())?,
            raw
        );
        assert!(decode_signature_text("short").is_err());
        Ok(())
    }
}
