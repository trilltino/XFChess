use bevy::prelude::info;
use solana_client::rpc_client::RpcClient;
use solana_commitment_config::CommitmentConfig;
use solana_sdk::{
    instruction::Instruction,
    message::{v0, VersionedMessage},
    pubkey::Pubkey,
    signature::{Keypair, NullSigner, Signature, Signer},
    transaction::{Transaction, VersionedTransaction},
};
use xfchess_client_compat::prelude::*;

// Signing goes to the desktop wallet bridge (Tauri) on desktop and to the native
// wallet (Mobile Wallet Adapter or Privy) on Android. Everything around the
// signature (blockhash, simulation, checking what came back, submitting) is shared.

#[cfg(not(target_os = "android"))]
const SIGN_TIMEOUT_SECS: u64 = 120;

// wallet_bridge_port lives outside the solana feature gate so UI status polling can use it.
#[cfg(not(target_os = "android"))]
use crate::multiplayer::network::vps::wallet_bridge_port;

#[cfg(not(target_os = "android"))]
pub fn wallet_bridge_base_url() -> String {
    format!("http://127.0.0.1:{}", wallet_bridge_port())
}

/// Opens the profile step: the wallet popup on desktop, the in-game form on Android.
pub fn open_profile_step() {
    #[cfg(target_os = "android")]
    crate::platform::native_login::open_onboarding(
        crate::platform::native_login::OnboardingStep::Profile,
    );
    #[cfg(not(target_os = "android"))]
    open_wallet_step("profile-step", "/api/open-profile-step");
}

/// Opens the email-only step, used before a wager when the account has no email on
/// file: the wallet popup on desktop, the in-game form on Android.
pub fn open_email_step() {
    #[cfg(target_os = "android")]
    crate::platform::native_login::open_onboarding(
        crate::platform::native_login::OnboardingStep::Email,
    );
    #[cfg(not(target_os = "android"))]
    open_wallet_step("email-step", "/api/open-email-step");
}

#[cfg(not(target_os = "android"))]
fn open_wallet_step(task: &'static str, route: &'static str) {
    crate::core::net_task::spawn_detached(task, move || {
        if let Err(error) = configure_wallet_bridge() {
            bevy::prelude::warn!(%error, "Wallet bridge configuration failed");
            return;
        }
        let url = format!("{}{route}", wallet_bridge_base_url());
        match bridge_http_client()
            .and_then(|client| client.post(&url).send().map_err(|error| error.to_string()))
        {
            Ok(resp) if resp.status().is_success() => {}
            Ok(resp) => bevy::prelude::warn!(
                "[{task}] bridge at {url} responded {} — popup will not open",
                resp.status()
            ),
            Err(e) => bevy::prelude::warn!(
                "[{task}] could not reach this instance's Tauri bridge at {url}: {e} — \
                 popup will not open. If running two local instances, confirm this one's \
                 XFCHESS_WALLET_PORT was actually set before xfchess-tauri started (a mismatch \
                 leaves that bridge silently running with no HTTP server bound)."
            ),
        }
    });
}

#[cfg(not(target_os = "android"))]
fn configure_wallet_bridge() -> Result<(), String> {
    let client = bridge_http_client()?;
    let response = client
        .get(format!("{}/status", wallet_bridge_base_url()))
        .header("X-Game-Pid", std::process::id())
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| error.to_string())?;
    #[cfg(windows)]
    if let Ok(status) = response.json::<serde_json::Value>() {
        if let Some(pid) = status["bridge_pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
        {
            grant_wallet_foreground(pid);
        }
    }
    #[cfg(not(windows))]
    drop(response);
    client
        .post(format!("{}/api/set-backend-url", wallet_bridge_base_url()))
        .json(&serde_json::json!({ "url": crate::multiplayer::network::vps::vps_base() }))
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn grant_wallet_foreground(pid: u32) {
    // SAFETY: this scalar PID grants foreground permission without transferring ownership.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
    }
}

#[cfg(not(target_os = "android"))]
fn tcp_port_range() -> std::ops::RangeInclusive<u16> {
    let base: u16 = wallet_bridge_port();
    base.saturating_sub(11)..=base.saturating_sub(2)
}

#[cfg(not(target_os = "android"))]
fn wallet_bridge_port_file() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "xfchess-wallet-bridge-{}.port",
        wallet_bridge_port()
    ))
}

#[cfg(not(target_os = "android"))]
fn discovered_bridge_port() -> Option<u16> {
    std::fs::read_to_string(wallet_bridge_port_file())
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|port| tcp_port_range().contains(port))
}

#[cfg(not(target_os = "android"))]
pub fn candidate_ports() -> Vec<u16> {
    let mut ports = Vec::with_capacity(11);
    if let Some(p) = discovered_bridge_port() {
        ports.push(p);
    }
    for p in tcp_port_range() {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    ports
}

/// Start connecting a wallet: opens the wallet popup on desktop, the wallet chooser on
/// Android.
#[cfg(target_os = "android")]
pub fn open_wallet_connect() {
    crate::platform::native_login::request_connect();
}

#[cfg(not(target_os = "android"))]
pub fn open_wallet_connect() {
    crate::core::net_task::spawn_detached("open-wallet", || {
        if let Err(error) = configure_wallet_bridge() {
            bevy::prelude::warn!(%error, "Wallet bridge configuration failed");
            return;
        }
        let client = match bridge_http_client() {
            Ok(client) => client,
            Err(error) => {
                bevy::prelude::warn!(%error, "Wallet bridge client unavailable");
                return;
            }
        };
        let _ = client
            .post(format!("{}/api/wallet/open", wallet_bridge_base_url()))
            .send();
    });
}

#[cfg(not(target_os = "android"))]
fn bridge_http_client() -> Result<reqwest::blocking::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::blocking::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .map_err(|error| format!("Wallet bridge HTTP client: {error}"))
        })
        .clone()
}

fn wallet_signable_blockhash(rpc: &RpcClient) -> Result<solana_sdk::hash::Hash, String> {
    rpc.get_latest_blockhash_with_commitment(CommitmentConfig::finalized())
        .map(|(hash, _last_valid_block_height)| hash)
        .map_err(|e| format!("get_latest_blockhash: {}", e))
}

const COMPUTE_BUDGET_PROGRAM: Pubkey =
    Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
/// `ComputeBudgetInstruction::SetComputeUnitPrice`.
const SET_COMPUTE_UNIT_PRICE: u8 = 3;
/// About 0.000004 SOL on a two-instruction transaction.
const PRIORITY_FEE_MICRO_LAMPORTS: u64 = 10_000;

/// Phantom puts its own priority fee into a transaction that has no signature and no
/// compute unit price, which changes the message, so the wallet page, this module and
/// the server's co-signing all refuse it. It leaves a transaction that already sets a
/// price alone, so every transaction the game builds for a wallet carries one.
fn with_priority_fee(instructions: &[Instruction]) -> Vec<Instruction> {
    let priced = instructions.iter().any(|ix| {
        ix.program_id == COMPUTE_BUDGET_PROGRAM && ix.data.first() == Some(&SET_COMPUTE_UNIT_PRICE)
    });
    let mut all = Vec::with_capacity(instructions.len() + 1);
    if !priced {
        let mut data = vec![SET_COMPUTE_UNIT_PRICE];
        data.extend_from_slice(&PRIORITY_FEE_MICRO_LAMPORTS.to_le_bytes());
        all.push(Instruction {
            program_id: COMPUTE_BUDGET_PROGRAM,
            accounts: Vec::new(),
            data,
        });
    }
    all.extend_from_slice(instructions);
    all
}

pub fn sign_only(
    rpc_url: &str,
    wallet_pubkey: Pubkey,
    instructions: &[Instruction],
    local_signers: &[&Keypair],
    deferred_signers: &[Pubkey],
    label: &str,
) -> Result<Vec<u8>, String> {
    use std::time::Instant;

    let start = Instant::now();
    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
    let step_start = Instant::now();
    let blockhash = wallet_signable_blockhash(&rpc)?;
    info!(
        "[WALLET-SIGN] latest blockhash fetched for '{label}' in {:?}",
        step_start.elapsed()
    );

    // Use legacy Transaction to match wallet UI
    let mut tx =
        Transaction::new_with_payer(&with_priority_fee(instructions), Some(&wallet_pubkey));

    for keypair in local_signers {
        tx.try_partial_sign(&[*keypair], blockhash)
            .map_err(|e| format!("local_sign: {}", e))?;
    }

    tx.try_partial_sign(&[&NullSigner::new(&wallet_pubkey)], blockhash)
        .map_err(|e| format!("partial_sign: {}", e))?;

    let tx_bytes = bincode::serialize(&tx).map_err(|e| format!("serialize_tx: {}", e))?;
    simulate_before_signing(&rpc, &VersionedTransaction::from(tx))?;
    let step_start = Instant::now();
    let signed = send_to_wallet_with_deferred_signers(&tx_bytes, label, deferred_signers)?;
    info!(
        "[WALLET-SIGN] wallet returned '{label}' in {:?} (total {:?})",
        step_start.elapsed(),
        start.elapsed()
    );
    Ok(signed)
}

pub fn sign_and_send(
    rpc_url: &str,
    wallet_pubkey: Pubkey,
    instructions: &[Instruction],
    local_signers: &[&Keypair],
    label: &str,
) -> Result<Signature, String> {
    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());

    let step_start = std::time::Instant::now();
    let blockhash = wallet_signable_blockhash(&rpc)?;
    info!(
        "[WALLET-SIGN] latest blockhash fetched for '{label}' in {:?}",
        step_start.elapsed()
    );

    let message = v0::Message::try_compile(
        &wallet_pubkey,
        &with_priority_fee(instructions),
        &[],
        blockhash,
    )
    .map_err(|e| format!("compile_message: {}", e))?;

    // NullSigner produces a zero-signature placeholder for the wallet (fee-payer).
    // Phantom replaces it with the real signature via the Tauri signing bridge.
    let wallet_null = NullSigner::new(&wallet_pubkey);
    let mut dyn_signers: Vec<&dyn Signer> = vec![&wallet_null as &dyn Signer];
    for k in local_signers {
        dyn_signers.push(*k as &dyn Signer);
    }

    let tx = VersionedTransaction::try_new(VersionedMessage::V0(message), dyn_signers.as_slice())
        .map_err(|e| format!("build_tx: {}", e))?;

    let tx_bytes = bincode::serialize(&tx).map_err(|e| format!("serialize_tx: {}", e))?;

    simulate_before_signing(&rpc, &tx)?;

    let step_start = std::time::Instant::now();
    let signature = sign_then_submit(rpc_url, &tx_bytes, label)?;
    info!(
        "[WALLET-SIGN] '{label}' signed and submitted in {:?}",
        step_start.elapsed()
    );
    Ok(signature)
}

pub fn sign_and_send_b64(rpc_url: &str, tx_b64: &str, label: &str) -> Result<Signature, String> {
    use base64::{engine::general_purpose, Engine as _};

    let tx_bytes = general_purpose::STANDARD
        .decode(tx_b64)
        .map_err(|e| format!("decode_b64: {}", e))?;

    let tx: VersionedTransaction =
        bincode::deserialize(&tx_bytes).map_err(|e| format!("deserialize_tx: {e}"))?;
    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
    simulate_before_signing(&rpc, &tx)?;

    sign_then_submit(rpc_url, &tx_bytes, label)
}

pub fn sign_message(message: &str, label: &str) -> Result<Vec<u8>, String> {
    let wallet = connected_wallet()?;
    let bytes = wallet_sign_message(message.as_bytes(), label)?;
    let signature = Signature::try_from(bytes.as_slice())
        .map_err(|e| format!("Invalid message signature: {e}"))?;
    if !signature.verify(wallet.as_ref(), message.as_bytes()) {
        return Err("Wallet returned an invalid message signature".into());
    }
    Ok(bytes)
}

fn simulate_before_signing(rpc: &RpcClient, tx: &VersionedTransaction) -> Result<(), String> {
    let response = rpc
        .simulate_sdk_transaction_with_config(
            tx,
            solana_client::rpc_config::RpcSimulateTransactionConfig {
                sig_verify: false,
                commitment: Some(CommitmentConfig::confirmed()),
                ..Default::default()
            },
        )
        .map_err(|e| format!("Transaction simulation: {e}"))?;
    if let Some(error) = response.value.err {
        let logs = response.value.logs.unwrap_or_default();
        bevy::prelude::warn!(
            ?error,
            ?logs,
            "Transaction simulation failed before wallet signing"
        );
        let detail = logs.iter().rev().find(|line| {
            line.contains("insufficient lamports")
                || line.starts_with("Program log: AnchorError")
                || line.starts_with("Program log: Error")
        });
        return Err(match detail {
            Some(detail) => format!("Transaction simulation failed: {error}. {detail}"),
            None => format!("Transaction simulation failed: {error}"),
        });
    }
    Ok(())
}

fn validate_signed_transaction(
    original: &[u8],
    signed: &[u8],
    deferred_signers: &[Pubkey],
) -> Result<(), String> {
    let original: VersionedTransaction = bincode::deserialize(original)
        .map_err(|e| format!("Invalid requested transaction: {e}"))?;
    let signed: VersionedTransaction =
        bincode::deserialize(signed).map_err(|e| format!("Invalid wallet transaction: {e}"))?;
    if original.message != signed.message {
        return Err("Wallet changed the requested transaction".into());
    }
    signed
        .sanitize()
        .map_err(|e| format!("Invalid wallet transaction: {e}"))?;
    let message = signed.message.serialize();
    let required = usize::from(signed.message.header().num_required_signatures);
    if signed.signatures.len() != required {
        return Err("Wallet returned the wrong number of signatures".into());
    }
    for (index, (signature, key)) in signed
        .signatures
        .iter()
        .zip(signed.message.static_account_keys())
        .enumerate()
    {
        // The wallet is always the fee payer. Only the explicitly named server
        // session key may remain unsigned until /session/activate co-signs.
        if index != 0 && *signature == Signature::default() && deferred_signers.contains(key) {
            continue;
        }
        if !signature.verify(key.as_ref(), &message) {
            return Err(format!("Invalid wallet signature for {key}"));
        }
    }
    if original.signatures.len() != signed.signatures.len()
        || original
            .signatures
            .iter()
            .zip(&signed.signatures)
            .any(|(before, after)| *before != Signature::default() && before != after)
    {
        return Err("Wallet replaced an existing signature".into());
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
const MAX_RESP_LEN: u32 = 64 * 1024;

/// The bridge's longest refusal reason (`MAX_REFUSAL_LEN` in the Tauri bridge).
#[cfg(not(target_os = "android"))]
const MAX_REFUSAL_LEN: u32 = 512;

/// Why the bridge refused a request: it sends the reason, length-prefixed, after the
/// refusal marker. An older bridge closes the connection instead, which gives `None`.
#[cfg(not(target_os = "android"))]
fn refusal_reason(stream: &mut impl std::io::Read) -> Option<String> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).ok()?;
    let len = u32::from_le_bytes(len_buf);
    if len == 0 || len > MAX_REFUSAL_LEN {
        return None;
    }
    let mut reason = vec![0u8; len as usize];
    stream.read_exact(&mut reason).ok()?;
    let reason = String::from_utf8_lossy(&reason).trim().to_string();
    (!reason.is_empty()).then_some(reason)
}

fn send_to_wallet_with_deferred_signers(
    tx_bytes: &[u8],
    label: &str,
    deferred_signers: &[Pubkey],
) -> Result<Vec<u8>, String> {
    let signed = wallet_sign_transaction(tx_bytes, label)?;
    validate_signed_transaction(tx_bytes, &signed, deferred_signers)?;
    Ok(signed)
}

/// The connected wallet's address: the bridge's on desktop, the saved session's on Android.
#[cfg(not(target_os = "android"))]
fn connected_wallet() -> Result<Pubkey, String> {
    let status: serde_json::Value = bridge_http_client()?
        .get(format!("{}/status", wallet_bridge_base_url()))
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .map_err(|e| e.to_string())?;
    status["pubkey"]
        .as_str()
        .ok_or("Wallet is disconnected")?
        .parse()
        .map_err(|e| format!("Invalid wallet: {e}"))
}

#[cfg(target_os = "android")]
fn connected_wallet() -> Result<Pubkey, String> {
    native::session()?
        .pubkey
        .parse()
        .map_err(|e| format!("Invalid wallet: {e}"))
}

#[cfg(not(target_os = "android"))]
fn wallet_sign_transaction(tx_bytes: &[u8], label: &str) -> Result<Vec<u8>, String> {
    send_request_blocking(tx_bytes, label, false)
}

#[cfg(target_os = "android")]
fn wallet_sign_transaction(tx_bytes: &[u8], label: &str) -> Result<Vec<u8>, String> {
    info!("[WALLET-SIGN] asking the native wallet to sign '{label}'");
    native::sign_transaction(tx_bytes)
}

#[cfg(not(target_os = "android"))]
fn wallet_sign_message(message: &[u8], label: &str) -> Result<Vec<u8>, String> {
    send_request_blocking(message, label, true)
}

#[cfg(target_os = "android")]
fn wallet_sign_message(message: &[u8], label: &str) -> Result<Vec<u8>, String> {
    info!("[WALLET-SIGN] asking the native wallet to sign message '{label}'");
    native::sign_message(message)
}

/// Have the wallet sign `tx_bytes` (which it pays for alone) and get it on chain.
#[cfg(not(target_os = "android"))]
fn sign_then_submit(rpc_url: &str, tx_bytes: &[u8], label: &str) -> Result<Signature, String> {
    let signed = send_to_wallet_with_deferred_signers(tx_bytes, label, &[])?;
    submit_signed_to_rpc(rpc_url, &signed)
}

/// Have the wallet sign `tx_bytes` (which it pays for alone) and get it on chain. A wallet
/// app sends it itself, so only its confirmation is awaited here; a Privy wallet hands the
/// signed transaction back to be checked and sent.
#[cfg(target_os = "android")]
fn sign_then_submit(rpc_url: &str, tx_bytes: &[u8], label: &str) -> Result<Signature, String> {
    info!("[WALLET-SIGN] asking the native wallet to sign and send '{label}'");
    match native::sign_and_send(tx_bytes)? {
        native::Sent::Signature(signature) => {
            use super::submit::{poll_signature, SubmitConfig};
            let rpc =
                RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
            let config = SubmitConfig {
                poll_interval: std::time::Duration::from_millis(500),
                deadline: std::time::Duration::from_secs(30),
                ..SubmitConfig::fast()
            };
            poll_signature(&rpc, signature, config)
        }
        native::Sent::Signed(signed) => {
            validate_signed_transaction(tx_bytes, &signed, &[])?;
            submit_signed_to_rpc(rpc_url, &signed)
        }
    }
}

#[cfg(target_os = "android")]
mod native {
    use super::Signature;
    use crate::platform::native_wallet::{self, WalletOp, WalletReply};
    use crate::platform::wallet_session::{self, WalletSession};

    pub enum Sent {
        /// The wallet sent the transaction; this is its signature.
        Signature(Signature),
        /// The wallet only signed; the game must send this transaction.
        Signed(Vec<u8>),
    }

    pub fn session() -> Result<WalletSession, String> {
        wallet_session::load().ok_or_else(|| "Connect a wallet first".to_string())
    }

    fn transaction_bytes(reply: WalletReply) -> Result<Vec<u8>, String> {
        match reply {
            WalletReply::Bytes(bytes) => Ok(bytes),
            WalletReply::Text(text) => wallet_session::decode_transaction_text(&text),
        }
    }

    pub fn sign_transaction(tx_bytes: &[u8]) -> Result<Vec<u8>, String> {
        let reply =
            native_wallet::request(WalletOp::SignTransaction, session()?.provider, tx_bytes)?;
        transaction_bytes(reply)
    }

    pub fn sign_message(message: &[u8]) -> Result<Vec<u8>, String> {
        match native_wallet::request(WalletOp::SignMessage, session()?.provider, message)? {
            WalletReply::Bytes(bytes) => Ok(bytes),
            WalletReply::Text(text) => {
                wallet_session::decode_signature_text(&text).map(|sig| sig.to_vec())
            }
        }
    }

    pub fn sign_and_send(tx_bytes: &[u8]) -> Result<Sent, String> {
        let reply = native_wallet::request(WalletOp::SignAndSend, session()?.provider, tx_bytes)?;
        let bytes = transaction_bytes(reply)?;
        Ok(match <[u8; 64]>::try_from(bytes.as_slice()) {
            Ok(signature) => Sent::Signature(Signature::from(signature)),
            Err(_) => Sent::Signed(bytes),
        })
    }
}

#[cfg(not(target_os = "android"))]
fn send_request_blocking(tx_bytes: &[u8], label: &str, message: bool) -> Result<Vec<u8>, String> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};

    fn is_timeout(e: &std::io::Error) -> bool {
        matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        )
    }

    configure_wallet_bridge()?;
    let write_timeout = Duration::from_secs(5);
    let read_timeout = Duration::from_secs(SIGN_TIMEOUT_SECS + 5);

    // Server rejects anything longer (`MAX_LABEL_LEN` in apps/tauri/src/main.rs) —
    // truncate defensively rather than let a long label sink the whole request.
    let label_bytes = &label.as_bytes()[..label.len().min(256)];

    let mut last_err: Option<String> = None;
    let start = Instant::now();

    for port in candidate_ports() {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let mut probe = match TcpStream::connect_timeout(&address, Duration::from_millis(500)) {
            Ok(stream) => stream,
            Err(_) => continue,
        };
        let _ = probe.set_read_timeout(Some(Duration::from_secs(1)));
        let _ = probe.set_write_timeout(Some(Duration::from_secs(1)));
        let mut identity = [0u8; 4];
        if probe.write_all(b"INFO").is_err()
            || probe.read_exact(&mut identity).is_err()
            || u32::from_le_bytes(identity) != u32::from(wallet_bridge_port())
        {
            continue;
        }
        let mut stream = match TcpStream::connect_timeout(&address, Duration::from_millis(500)) {
            Ok(s) => s,
            Err(_) => continue,
        };
        info!("[WALLET-SIGN] connected to wallet bridge port {port} for '{label}'");

        let _ = stream.set_write_timeout(Some(write_timeout));
        let _ = stream.set_read_timeout(Some(read_timeout));

        let label_len = label_bytes.len() as u32;
        let len = tx_bytes.len() as u32;
        let write_ok = (!message || stream.write_all(b"MSIG").is_ok())
            && stream.write_all(&label_len.to_le_bytes()).is_ok()
            && stream.write_all(label_bytes).is_ok()
            && stream.write_all(&len.to_le_bytes()).is_ok()
            && stream.write_all(tx_bytes).is_ok();
        if !write_ok {
            last_err = Some(format!("write to port {port} failed"));
            continue;
        }
        info!(
            "[WALLET-SIGN] sent '{}' request to bridge port {port} in {:?}; waiting for wallet",
            label,
            start.elapsed()
        );

        let mut len_buf = [0u8; 4];
        if let Err(e) = stream.read_exact(&mut len_buf) {
            if is_timeout(&e) {
                return Err(format!(
                    "Signing server closed connection before responding: {e}"
                ));
            }
            return Err(format!("Wallet bridge closed before responding: {e}"));
        }
        let resp_len = u32::from_le_bytes(len_buf);
        if resp_len == 0xFFFF_FFFF {
            return Err(refusal_reason(&mut stream).unwrap_or_else(|| {
                "The wallet did not sign the transaction (cancelled or closed?)".to_string()
            }));
        }
        if resp_len > MAX_RESP_LEN {
            last_err = Some(format!(
                "port {port} sent implausible response length {resp_len}"
            ));
            continue;
        }

        let mut buf = vec![0u8; resp_len as usize];
        match stream.read_exact(&mut buf) {
            Ok(_) => {
                info!(
                    "[WALLET-SIGN] received '{}' response from bridge port {port} in {:?}",
                    label,
                    start.elapsed()
                );
                return Ok(buf);
            }
            Err(e) if is_timeout(&e) => return Err(format!("read_signed_bytes: {}", e)),
            Err(e) => {
                last_err = Some(format!("read_signed_bytes (port {port}): {}", e));
                continue;
            }
        }
    }

    let range = tcp_port_range();
    Err(last_err.unwrap_or_else(|| {
        format!(
            "Could not connect to Tauri signing server on ports {}-{}",
            range.start(),
            range.end()
        )
    }))
}

fn submit_signed_to_rpc(rpc_url: &str, signed_bytes: &[u8]) -> Result<Signature, String> {
    use super::submit::{submit_and_poll, SubmitConfig};

    let signed_tx: VersionedTransaction =
        bincode::deserialize(signed_bytes).map_err(|e| format!("deserialize_signed_tx: {}", e))?;

    let rpc = RpcClient::new_with_commitment(rpc_url.to_string(), CommitmentConfig::confirmed());
    submit_and_poll(&rpc, &signed_tx, SubmitConfig::fast())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transaction_pair() -> Result<(Vec<u8>, Vec<u8>), Box<dyn std::error::Error>> {
        let wallet = Keypair::new();
        let local = Keypair::new();
        let instruction = Instruction {
            program_id: Pubkey::new_unique(),
            accounts: vec![solana_sdk::instruction::AccountMeta::new_readonly(
                local.pubkey(),
                true,
            )],
            data: vec![1],
        };
        let message = v0::Message::try_compile(
            &wallet.pubkey(),
            &[instruction],
            &[],
            solana_sdk::hash::Hash::new_unique(),
        )?;
        let original = VersionedTransaction::try_new(
            VersionedMessage::V0(message.clone()),
            &[
                &NullSigner::new(&wallet.pubkey()) as &dyn Signer,
                &local as &dyn Signer,
            ],
        )?;
        let signed =
            VersionedTransaction::try_new(VersionedMessage::V0(message), &[&wallet, &local])?;
        Ok((bincode::serialize(&original)?, bincode::serialize(&signed)?))
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn reads_the_bridges_refusal_reason() {
        let reason = "The wallet changed the requested transaction";
        let mut framed = (reason.len() as u32).to_le_bytes().to_vec();
        framed.extend_from_slice(reason.as_bytes());
        assert_eq!(
            refusal_reason(&mut framed.as_slice()).as_deref(),
            Some(reason)
        );
        // An older bridge sends nothing after the marker.
        assert_eq!(refusal_reason(&mut [].as_slice()), None);
    }

    #[test]
    fn every_wallet_transaction_sets_a_compute_unit_price_once() {
        let game = Instruction {
            program_id: Pubkey::new_unique(),
            accounts: Vec::new(),
            data: vec![1, 2, 3],
        };
        let priced = with_priority_fee(std::slice::from_ref(&game));
        assert_eq!(priced.len(), 2);
        assert_eq!(priced[0].program_id, COMPUTE_BUDGET_PROGRAM);
        assert_eq!(priced[0].data[0], SET_COMPUTE_UNIT_PRICE);
        assert_eq!(
            priced[0].data[1..],
            PRIORITY_FEE_MICRO_LAMPORTS.to_le_bytes()
        );
        assert_eq!(priced[1], game);
        // A transaction that already sets a price keeps the one it has.
        assert_eq!(with_priority_fee(&priced), priced);
    }

    #[test]
    fn accepts_the_requested_message_with_all_signatures() -> Result<(), Box<dyn std::error::Error>>
    {
        let (original, signed) = transaction_pair()?;
        assert!(validate_signed_transaction(&original, &signed, &[]).is_ok());

        Ok(())
    }

    #[test]
    fn rejects_an_altered_transaction() -> Result<(), Box<dyn std::error::Error>> {
        let (original, signed) = transaction_pair()?;
        let mut signed: VersionedTransaction = bincode::deserialize(&signed)?;
        if let VersionedMessage::V0(message) = &mut signed.message {
            message.recent_blockhash = solana_sdk::hash::Hash::new_unique();
        }
        assert!(
            validate_signed_transaction(&original, &bincode::serialize(&signed)?, &[]).is_err()
        );

        Ok(())
    }

    #[test]
    fn rejects_an_unsigned_wallet_response() -> Result<(), Box<dyn std::error::Error>> {
        let (original, _) = transaction_pair()?;
        assert!(validate_signed_transaction(&original, &original, &[]).is_err());

        Ok(())
    }

    #[test]
    fn defers_only_the_named_server_signer_and_still_requires_wallet_approval(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (original, signed) = transaction_pair()?;
        let mut original: VersionedTransaction = bincode::deserialize(&original)?;
        let mut signed: VersionedTransaction = bincode::deserialize(&signed)?;
        let server = signed.message.static_account_keys()[1];
        original.signatures[1] = Signature::default();
        signed.signatures[1] = Signature::default();
        let before = bincode::serialize(&original)?;
        let after = bincode::serialize(&signed)?;
        assert!(validate_signed_transaction(&before, &after, &[server]).is_ok());
        assert!(validate_signed_transaction(&before, &after, &[]).is_err());
        assert!(validate_signed_transaction(&before, &after, &[Pubkey::new_unique()]).is_err());
        assert!(validate_signed_transaction(
            &before,
            &before,
            &[server, signed.message.static_account_keys()[0]]
        )
        .is_err());

        Ok(())
    }

    #[test]
    fn cannot_strip_an_existing_signature_even_if_that_signer_is_deferred(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (original, signed) = transaction_pair()?;
        let mut signed: VersionedTransaction = bincode::deserialize(&signed)?;
        let server = signed.message.static_account_keys()[1];
        signed.signatures[1] = Signature::default();
        assert!(
            validate_signed_transaction(&original, &bincode::serialize(&signed)?, &[server])
                .is_err()
        );

        Ok(())
    }
}
