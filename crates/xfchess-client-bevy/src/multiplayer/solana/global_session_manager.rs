use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose, Engine as _};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use solana_sdk::{
    instruction::AccountMeta,
    pubkey::Pubkey,
    signature::{Keypair, Signer},
    transaction::Transaction,
};
use solana_system_interface::program as system_program;
use std::path::PathBuf;
use std::sync::Arc;

const SEED: &[u8] = b"global_session";

pub fn find_global_session_pda(program_id: &Pubkey, player: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[SEED, player.as_ref()], program_id)
}

pub fn global_session_is_live_onchain(rpc_url: &str, session_pda: &Pubkey) -> bool {
    use solana_client::rpc_client::RpcClient;
    use solana_commitment_config::CommitmentConfig;

    const MIN_LEN: usize = 108;

    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
    let Ok(data) = rpc.get_account_data(session_pda) else {
        return false;
    };
    if data.len() < MIN_LEN {
        return false;
    }

    let expires_at = i64::from_le_bytes(data[72..80].try_into().unwrap_or_default());
    let games_remaining = u16::from_le_bytes(data[104..106].try_into().unwrap_or_default());
    let enabled = data[106] != 0;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    enabled && now < expires_at && games_remaining > 0
}

pub fn global_session_account_exists(rpc_url: &str, session_pda: &Pubkey) -> bool {
    use solana_client::rpc_client::RpcClient;
    use solana_commitment_config::CommitmentConfig;

    const MIN_LEN: usize = 108;

    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
    rpc.get_account_data(session_pda)
        .map(|data| data.len() >= MIN_LEN)
        .unwrap_or(false)
}

/// Bytes the vault pays rent for when it creates a game: the Game account and its
/// RecoveryIdentity. A test pins both to the program crate.
const CREATE_ACCOUNT_SPACES: [usize; 2] = [5_565, 90];

/// What the quick-sign vault must pay for besides the wager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultUse {
    /// Creating also pays the rent of the two accounts in [`CREATE_ACCOUNT_SPACES`].
    Create,
    Join,
}

impl VaultUse {
    fn account_spaces(self) -> &'static [usize] {
        match self {
            Self::Create => &CREATE_ACCOUNT_SPACES,
            Self::Join => &[],
        }
    }
}

pub fn check_global_session_can_afford_wager(
    rpc_url: &str,
    session_pda: &Pubkey,
    wager_lamports: u64,
    vault_use: VaultUse,
) -> Result<(), String> {
    use solana_client::rpc_client::RpcClient;
    use solana_commitment_config::CommitmentConfig;

    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
    let account = rpc
        .get_account(session_pda)
        .map_err(|e| format!("Could not read quick-sign session balance: {e}"))?;

    let rent_exempt_min = rpc
        .get_minimum_balance_for_rent_exemption(account.data.len())
        .unwrap_or(0);
    let spendable = account.lamports.saturating_sub(rent_exempt_min);
    // Read from the cluster: rent changes, and a flat estimate fell below the real cost.
    let mut game_rent = 0u64;
    for space in vault_use.account_spaces() {
        let rent = rpc
            .get_minimum_balance_for_rent_exemption(*space)
            .map_err(|e| format!("Could not read the cost of a game account: {e}"))?;
        game_rent = game_rent.saturating_add(rent);
    }
    let required = wager_lamports.saturating_add(game_rent);

    if spendable < required {
        return Err(format!(
            "Quick-sign session balance too low for this wager: has {:.4} SOL spendable, \
             needs ~{:.4} SOL (wager + game setup cost). Re-authorize quick-sign to top up.",
            spendable as f64 / 1_000_000_000.0,
            required as f64 / 1_000_000_000.0,
        ));
    }
    Ok(())
}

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

fn anchor_discriminator(name: &str) -> [u8; 8] {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(format!("global:{name}").as_bytes());
    let mut discriminator = [0u8; 8];
    discriminator.copy_from_slice(&hash[..8]);
    discriminator
}

#[derive(Debug, Clone)]
pub struct AuthorizeGlobalSessionArgs {
    pub session_key: Pubkey,
    pub duration_secs: Option<i64>,
    pub spending_limit: Option<u64>,
    pub max_wager: Option<u64>,
    pub games: Option<u16>,
    pub deposit_lamports: u64,
}

pub fn build_authorize_global_session_ix(
    program_id: &Pubkey,
    player: &Pubkey,
    session_pda: &Pubkey,
    args: AuthorizeGlobalSessionArgs,
) -> solana_sdk::instruction::Instruction {
    let discriminator = anchor_discriminator("authorize_global_session");

    let mut data = Vec::with_capacity(128);
    data.extend_from_slice(&discriminator);
    // AuthorizeGlobalSessionArgs (Borsh layout)
    data.extend_from_slice(args.session_key.as_ref());
    push_option_i64(&mut data, args.duration_secs);
    push_option_u64(&mut data, args.spending_limit);
    push_option_u64(&mut data, args.max_wager);
    push_option_u16(&mut data, args.games);
    data.extend_from_slice(&args.deposit_lamports.to_le_bytes());

    let accounts = vec![
        AccountMeta::new(*session_pda, false),
        AccountMeta::new(*player, true),
        AccountMeta::new_readonly(system_program::id(), false),
    ];

    solana_sdk::instruction::Instruction {
        program_id: *program_id,
        accounts,
        data,
    }
}

pub fn build_revoke_global_session_ix(
    program_id: &Pubkey,
    player: &Pubkey,
    session_pda: &Pubkey,
) -> solana_sdk::instruction::Instruction {
    let discriminator = anchor_discriminator("revoke_global_session");

    let accounts = vec![
        AccountMeta::new(*session_pda, false),
        AccountMeta::new(*player, true),
    ];

    solana_sdk::instruction::Instruction {
        program_id: *program_id,
        accounts,
        data: discriminator.to_vec(),
    }
}

pub fn build_withdraw_global_session_ix(
    program_id: &Pubkey,
    player: &Pubkey,
    session_pda: &Pubkey,
) -> solana_sdk::instruction::Instruction {
    let discriminator = anchor_discriminator("withdraw_global_session");

    let accounts = vec![
        AccountMeta::new(*session_pda, false),
        AccountMeta::new(*player, true),
    ];

    solana_sdk::instruction::Instruction {
        program_id: *program_id,
        accounts,
        data: discriminator.to_vec(),
    }
}

pub fn build_global_create_game_ix(
    program_id: &Pubkey,
    session_pda: &Pubkey,
    session_signer: &Pubkey,
    player: &Pubkey,
    game_pda: &Pubkey,
    escrow_pda: &Pubkey,
    game_id: u64,
    wager_amount: u64,
    match_type: u8,
    platform_fee: u64,
    base_time_seconds: u64,
    increment_seconds: u16,
) -> solana_sdk::instruction::Instruction {
    let discriminator = anchor_discriminator("global_create_game");

    let mut data = Vec::with_capacity(128);
    data.extend_from_slice(&discriminator);
    data.extend_from_slice(&game_id.to_le_bytes());
    data.extend_from_slice(&wager_amount.to_le_bytes());
    data.push(match_type);
    // platform_fee: u64 LE (universal fee from live SOL/GBP rate, replaces country String)
    data.extend_from_slice(&platform_fee.to_le_bytes());
    data.extend_from_slice(&base_time_seconds.to_le_bytes());
    data.extend_from_slice(&increment_seconds.to_le_bytes());

    let accounts = vec![
        AccountMeta::new(*session_pda, false),
        AccountMeta::new_readonly(*session_signer, true),
        AccountMeta::new_readonly(*player, false),
        AccountMeta::new(*game_pda, false),
        AccountMeta::new(*escrow_pda, false),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &game_id.to_le_bytes()],
                program_id,
            )
            .0,
            false,
        ),
    ];

    solana_sdk::instruction::Instruction {
        program_id: *program_id,
        accounts,
        data,
    }
}

pub fn build_global_join_game_ix(
    program_id: &Pubkey,
    session_pda: &Pubkey,
    session_signer: &Pubkey,
    player: &Pubkey,
    game_pda: &Pubkey,
    player_profile_pda: &Pubkey,
    white_profile_pda: &Pubkey,
    escrow_pda: &Pubkey,
    game_id: u64,
) -> solana_sdk::instruction::Instruction {
    let discriminator = anchor_discriminator("global_join_game");

    let mut data = Vec::with_capacity(16);
    data.extend_from_slice(&discriminator);
    data.extend_from_slice(&game_id.to_le_bytes());

    let accounts = vec![
        AccountMeta::new(*session_pda, false),
        AccountMeta::new_readonly(*session_signer, true),
        AccountMeta::new_readonly(*player, false),
        AccountMeta::new(*game_pda, false),
        AccountMeta::new_readonly(*player_profile_pda, false),
        AccountMeta::new_readonly(*white_profile_pda, false),
        AccountMeta::new(*escrow_pda, false),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &game_id.to_le_bytes()],
                program_id,
            )
            .0,
            false,
        ),
    ];

    solana_sdk::instruction::Instruction {
        program_id: *program_id,
        accounts,
        data,
    }
}

pub fn build_first_time_auth_tx(
    program_id: &Pubkey,
    player: &Pubkey,
    session_key: Pubkey,
    deposit_lamports: u64,
) -> (Transaction, Pubkey) {
    let (session_pda, _bump) = find_global_session_pda(program_id, player);
    let authorize_ix = build_authorize_global_session_ix(
        program_id,
        player,
        &session_pda,
        AuthorizeGlobalSessionArgs {
            session_key,
            duration_secs: None,
            spending_limit: None,
            max_wager: None,
            games: None,
            deposit_lamports,
        },
    );
    let tx = Transaction::new_with_payer(&[authorize_ix], Some(player));
    (tx, session_pda)
}

fn push_option_i64(buf: &mut Vec<u8>, v: Option<i64>) {
    match v {
        Some(x) => {
            buf.push(1);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        None => buf.push(0),
    }
}

fn push_option_u64(buf: &mut Vec<u8>, v: Option<u64>) {
    match v {
        Some(x) => {
            buf.push(1);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        None => buf.push(0),
    }
}

fn push_option_u16(buf: &mut Vec<u8>, v: Option<u16>) {
    match v {
        Some(x) => {
            buf.push(1);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        None => buf.push(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creating_pays_for_the_programs_two_accounts_and_joining_for_none() {
        use anchor_lang::Space;
        assert_eq!(
            VaultUse::Create.account_spaces(),
            [
                xfchess_game::fide::FIDE_GAME_SPACE,
                8 + xfchess_game::state::RecoveryIdentity::INIT_SPACE,
            ]
        );
        assert!(VaultUse::Join.account_spaces().is_empty());
    }

    #[test]
    fn discriminators_match_anchor_generated_encoding() {
        use anchor_lang::InstructionData;

        let program_id = Pubkey::new_unique();
        let player = Pubkey::new_unique();
        let session_pda = Pubkey::new_unique();
        let session_signer = Pubkey::new_unique();
        let game_pda = Pubkey::new_unique();
        let escrow_pda = Pubkey::new_unique();
        let player_profile_pda = Pubkey::new_unique();
        let white_profile_pda = Pubkey::new_unique();

        let authorize_args = AuthorizeGlobalSessionArgs {
            session_key: Pubkey::new_unique(),
            duration_secs: None,
            spending_limit: None,
            max_wager: None,
            games: None,
            deposit_lamports: 123,
        };
        let ix = build_authorize_global_session_ix(
            &program_id,
            &player,
            &session_pda,
            authorize_args.clone(),
        );
        let expected = xfchess_game::instruction::AuthorizeGlobalSession {
            args: xfchess_game::AuthorizeGlobalSessionArgs {
                session_key: authorize_args.session_key,
                duration_secs: authorize_args.duration_secs,
                spending_limit: authorize_args.spending_limit,
                max_wager: authorize_args.max_wager,
                games: authorize_args.games,
                deposit_lamports: authorize_args.deposit_lamports,
            },
        }
        .data();
        assert_eq!(ix.data, expected);

        let ix = build_revoke_global_session_ix(&program_id, &player, &session_pda);
        let expected = xfchess_game::instruction::RevokeGlobalSession {}.data();
        assert_eq!(ix.data, expected);

        // MatchType::Rated == discriminant 1 — build_global_create_game_ix takes
        // the raw discriminant byte, so this must match the enum's real encoding.
        let ix = build_global_create_game_ix(
            &program_id,
            &session_pda,
            &session_signer,
            &player,
            &game_pda,
            &escrow_pda,
            1,
            2,
            1,
            4,
            5,
            6,
        );
        let expected = xfchess_game::instruction::GlobalCreateGame {
            game_id: 1,
            wager_amount: 2,
            match_type: xfchess_game::state::MatchType::Rated,
            platform_fee: 4,
            base_time_seconds: 5,
            increment_seconds: 6,
        }
        .data();
        assert_eq!(ix.data, expected);

        let ix = build_global_join_game_ix(
            &program_id,
            &session_pda,
            &session_signer,
            &player,
            &game_pda,
            &player_profile_pda,
            &white_profile_pda,
            &escrow_pda,
            7,
        );
        let expected = xfchess_game::instruction::GlobalJoinGame { game_id: 7 }.data();
        assert_eq!(ix.data, expected);
    }

    #[test]
    fn global_session_pda_deterministic() {
        let prog = Pubkey::new_unique();
        let player = Pubkey::new_unique();
        let (a, ba) = find_global_session_pda(&prog, &player);
        let (b, bb) = find_global_session_pda(&prog, &player);
        assert_eq!(a, b);
        assert_eq!(ba, bb);
    }

    #[test]
    fn different_players_different_pdas() {
        let prog = Pubkey::new_unique();
        let (a, _) = find_global_session_pda(&prog, &Pubkey::new_unique());
        let (b, _) = find_global_session_pda(&prog, &Pubkey::new_unique());
        assert_ne!(a, b);
    }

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
