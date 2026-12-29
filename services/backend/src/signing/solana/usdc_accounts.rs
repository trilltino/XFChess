//! The USDC accounts money moves between: made before a payout needs them, and read to
//! see what a game still holds.

use anyhow::Context as _;
use solana_client::rpc_client::RpcClient;
use solana_commitment_config::CommitmentConfig;
use solana_sdk::{
    pubkey::Pubkey,
    signature::{Keypair, Signature, Signer},
};
use xfchess_client_solana::instructions::{create_usdc_account_ix, game_escrow, usdc_account};

/// Keeps each transaction well inside the size limit.
const ACCOUNTS_PER_TX: usize = 4;

/// Creates the USDC accounts of `owners` that do not exist, paid by `payer`. A player can
/// close their account during a game; the payout would fail without it. Blocking.
pub fn ensure_usdc_accounts(
    rpc: &RpcClient,
    payer: &Keypair,
    owners: &[Pubkey],
) -> anyhow::Result<()> {
    let mut missing = Vec::new();
    for batch in owners.chunks(100) {
        let accounts: Vec<Pubkey> = batch.iter().map(usdc_account).collect();
        let found = rpc
            .get_multiple_accounts(&accounts)
            .context("read USDC accounts")?;
        missing.extend(
            batch
                .iter()
                .zip(found)
                .filter(|(_, account)| account.is_none())
                .map(|(owner, _)| *owner),
        );
    }
    for batch in missing.chunks(ACCOUNTS_PER_TX) {
        let creates: Vec<_> = batch
            .iter()
            .map(|owner| create_usdc_account_ix(payer.pubkey(), *owner))
            .collect();
        super::sign_and_submit(rpc, payer, &creates).context("create USDC accounts")?;
    }
    Ok(())
}

/// Everyone a game staked in USDC can pay: both players and our treasury.
pub fn game_payees(program_id: &Pubkey, white: &Pubkey, black: &Pubkey) -> [Pubkey; 3] {
    let treasury = Pubkey::find_program_address(&[super::TREASURY_VAULT_SEED], program_id).0;
    [*white, *black, treasury]
}

/// The account a game's USDC stakes are held in.
pub fn game_usdc_escrow(program_id: &Pubkey, game_id: u64) -> Pubkey {
    usdc_account(&game_escrow(program_id, game_id))
}

/// The amount in a token account's data.
pub fn token_amount(data: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(64..72)?.try_into().ok()?))
}

/// What `owner` can pay from: their standard USDC account. Blocking.
pub fn spendable(rpc: &RpcClient, owner: &Pubkey) -> anyhow::Result<u64> {
    Ok(rpc
        .get_account_with_commitment(&usdc_account(owner), rpc.commitment())
        .context("read USDC balance")?
        .value
        .and_then(|account| token_amount(&account.data))
        .unwrap_or(0))
}

/// Refunds a game whose account was lost on the rollup: signed by the dispute key, with
/// any missing payout account paid for by `payer`. Blocking.
pub fn recover_stuck_delegation(
    rpc: &RpcClient,
    dispute_authority: &Keypair,
    payer: &Keypair,
    program_id: &Pubkey,
    game_id: u64,
    white: &Pubkey,
    black: &Pubkey,
) -> anyhow::Result<Signature> {
    let staked = holds_usdc_stakes(rpc, program_id, game_id)?;
    if staked {
        ensure_usdc_accounts(rpc, payer, &game_payees(program_id, white, black))?;
    }
    let ix = super::recover_stuck_delegation_ix(
        program_id,
        game_id,
        white,
        black,
        &dispute_authority.pubkey(),
        staked,
    );
    Ok(super::sign_and_submit(rpc, dispute_authority, &[ix])?)
}

/// Whether a game's USDC stakes are still held. Blocking.
pub fn holds_usdc_stakes(
    rpc: &RpcClient,
    program_id: &Pubkey,
    game_id: u64,
) -> anyhow::Result<bool> {
    let account = rpc
        .get_account_with_commitment(
            &game_usdc_escrow(program_id, game_id),
            CommitmentConfig::confirmed(),
        )
        .context("read the game's USDC")?
        .value;
    Ok(account
        .and_then(|a| token_amount(&a.data))
        .is_some_and(|units| units > 0))
}
