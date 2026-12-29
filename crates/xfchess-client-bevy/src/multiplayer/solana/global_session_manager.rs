use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose, Engine as _};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use solana_sdk::{
    pubkey::Pubkey,
    signature::{Keypair, Signer},
};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone)]
pub struct GlobalSessionKeyData {
    pub session_pubkey: String,
    pub session_private_key: String,
    pub wallet_pubkey: String,
    pub expires_at: i64,
    pub created_at: DateTime<Utc>,
}

pub struct GlobalSessionKeyManager {
    keypair: Arc<Keypair>,
    encryption_key: Vec<u8>,
    data_dir: PathBuf,
}

fn instance_scoped_dir(base: PathBuf, wallet_port: Option<&str>) -> PathBuf {
    match wallet_port.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) if p != "7454" => base.join(format!("instance_{p}")),
        _ => base,
    }
}

impl GlobalSessionKeyManager {
    fn storage_dir() -> PathBuf {
        let base = crate::platform::paths()
            .global_session_data
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("XFChess"));
        instance_scoped_dir(base, std::env::var("XFCHESS_WALLET_PORT").ok().as_deref())
    }

    fn derive_key(wallet: &Pubkey) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        Sha256::digest(wallet.as_ref()).to_vec()
    }

    pub fn new(wallet: &Pubkey) -> Self {
        Self {
            keypair: Arc::new(Keypair::new()),
            encryption_key: Self::derive_key(wallet),
            data_dir: Self::storage_dir(),
        }
    }

    pub fn load_or_create(wallet: &Pubkey) -> Self {
        Self::load(wallet).unwrap_or_else(|_| Self::new(wallet))
    }

    pub fn pubkey(&self) -> Pubkey {
        self.keypair.pubkey()
    }

    pub fn signer(&self) -> Arc<Keypair> {
        Arc::clone(&self.keypair)
    }

    pub fn save(&self, wallet: &Pubkey, duration_days: i64) -> Result<(), String> {
        let data = GlobalSessionKeyData {
            session_pubkey: self.keypair.pubkey().to_string(),
            session_private_key: bs58::encode(self.keypair.to_bytes()).into_string(),
            wallet_pubkey: wallet.to_string(),
            expires_at: Utc::now().timestamp() + duration_days * 86_400,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&data).map_err(|e| format!("serialize: {e}"))?;
        let cipher =
            Aes256Gcm::new_from_slice(&self.encryption_key).map_err(|e| format!("cipher: {e}"))?;
        let nonce = Nonce::from(*b"xfchess glob"); // 12 bytes
        let encrypted = cipher
            .encrypt(&nonce, json.as_bytes())
            .map_err(|e| format!("encrypt: {e}"))?;
        let encoded = general_purpose::STANDARD.encode(encrypted);
        std::fs::create_dir_all(&self.data_dir).map_err(|e| format!("mkdir: {e}"))?;
        std::fs::write(self.data_dir.join("global_session_key.enc"), encoded)
            .map_err(|e| format!("write: {e}"))
    }

    pub fn load(wallet: &Pubkey) -> Result<Self, String> {
        let data_dir = Self::storage_dir();
        let path = data_dir.join("global_session_key.enc");
        if !path.exists() {
            return Err("no file".into());
        }
        let encoded = std::fs::read_to_string(&path).map_err(|e| format!("read: {e}"))?;
        let encrypted = general_purpose::STANDARD
            .decode(encoded)
            .map_err(|e| format!("base64: {e}"))?;
        let key = Self::derive_key(wallet);
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher: {e}"))?;
        let nonce = Nonce::from(*b"xfchess glob");
        let decrypted = cipher
            .decrypt(&nonce, encrypted.as_ref())
            .map_err(|e| format!("decrypt: {e}"))?;
        let data: GlobalSessionKeyData =
            serde_json::from_slice(&decrypted).map_err(|e| format!("deserialize: {e}"))?;
        if data.wallet_pubkey != wallet.to_string() {
            return Err("wallet mismatch".into());
        }
        if data.expires_at < Utc::now().timestamp() {
            return Err("expired".into());
        }
        let bytes = bs58::decode(&data.session_private_key)
            .into_vec()
            .map_err(|e| format!("decode key: {e}"))?;
        let kp = Keypair::try_from(bytes.as_slice()).map_err(|e| format!("keypair: {e}"))?;
        Ok(Self {
            keypair: Arc::new(kp),
            encryption_key: key,
            data_dir,
        })
    }

    pub fn delete() -> Result<(), String> {
        let path = Self::storage_dir().join("global_session_key.enc");
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("delete: {e}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_dir_diverges_for_a_non_default_instance_port() {
        let base = PathBuf::from("/base");
        let p1 = instance_scoped_dir(base.clone(), None);
        let p2 = instance_scoped_dir(base.clone(), Some("7464"));
        assert_eq!(p1, base, "unset port must keep the pre-fix default path");
        assert_ne!(p1, p2, "a non-default port must get its own directory");
    }

    #[test]
    fn storage_dir_treats_explicit_default_port_same_as_unset() {
        let base = PathBuf::from("/base");
        let unset = instance_scoped_dir(base.clone(), None);
        let explicit_default = instance_scoped_dir(base.clone(), Some("7454"));
        let blank = instance_scoped_dir(base.clone(), Some("  "));
        assert_eq!(unset, explicit_default);
        assert_eq!(unset, blank);
    }
}
