//! Instruction builders for a sponsored USDC tournament prize.
//!
//! The prize lives in the associated token account of the tournament's
//! `t_usdc_prize` PDA. The sponsor funds it once before registration opens,
//! the prize crank pays winners from it, and a cancelled or finished
//! tournament sends what is left back to the sponsor.

use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
};

use super::instructions::anchor_discriminator;
use super::TOURNAMENT_SEED;

const TOURNAMENT_ESCROW_SEED: &[u8] = b"t_escrow";
const TOURNAMENT_USDC_PRIZE_SEED: &[u8] = b"t_usdc_prize";

pub const TOKEN_PROGRAM_ID: Pubkey =
    solana_sdk::pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const ASSOCIATED_TOKEN_PROGRAM_ID: Pubkey =
    solana_sdk::pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
/// Circle's USDC on devnet.
pub const DEVNET_USDC_MINT: Pubkey =
    solana_sdk::pubkey!("4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU");
/// Circle's USDC on mainnet; the mainnet program accepts no other prize mint.
pub const MAINNET_USDC_MINT: Pubkey =
    solana_sdk::pubkey!("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
/// USDC has six decimals on every cluster.
pub const USDC_DECIMALS: u8 = 6;

/// The classic SPL token account a wallet holds `mint` in.
pub fn associated_token_address(owner: &Pubkey, mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[owner.as_ref(), TOKEN_PROGRAM_ID.as_ref(), mint.as_ref()],
        &ASSOCIATED_TOKEN_PROGRAM_ID,
    )
    .0
}

/// Creates `owner`'s token account for `mint` if it does not exist yet; a no-op otherwise.
pub fn create_associated_token_account_idempotent_ix(
    payer: &Pubkey,
    owner: &Pubkey,
    mint: &Pubkey,
) -> Instruction {
    Instruction {
        program_id: ASSOCIATED_TOKEN_PROGRAM_ID,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(associated_token_address(owner, mint), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(solana_system_interface::program::id(), false),
            AccountMeta::new_readonly(TOKEN_PROGRAM_ID, false),
        ],
        // AssociatedTokenAccountInstruction::CreateIdempotent
        data: vec![1],
    }
}

fn tournament_pda(program_id: &Pubkey, tournament_id: u64) -> Pubkey {
    Pubkey::find_program_address(&[TOURNAMENT_SEED, &tournament_id.to_le_bytes()], program_id).0
}

/// The PDA that owns a tournament's USDC prize escrow.
pub fn usdc_prize_escrow_authority(program_id: &Pubkey, tournament_id: u64) -> Pubkey {
    Pubkey::find_program_address(
        &[TOURNAMENT_USDC_PRIZE_SEED, &tournament_id.to_le_bytes()],
        program_id,
    )
    .0
}

/// The token account holding a tournament's USDC prize.
pub fn usdc_prize_escrow(program_id: &Pubkey, tournament_id: u64, mint: &Pubkey) -> Pubkey {
    associated_token_address(
        &usdc_prize_escrow_authority(program_id, tournament_id),
        mint,
    )
}

/// Names the one wallet, besides the authority, allowed to fund the USDC prize.
pub fn set_usdc_prize_sponsor_ix(
    program_id: &Pubkey,
    tournament_id: u64,
    authority: &Pubkey,
    sponsor: &Pubkey,
) -> Instruction {
    let mut data = anchor_discriminator("set_usdc_prize_sponsor").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend_from_slice(sponsor.as_ref());
    Instruction {
        program_id: *program_id,
        accounts: vec![
            AccountMeta::new(tournament_pda(program_id, tournament_id), false),
            AccountMeta::new_readonly(*authority, true),
        ],
        data,
    }
}

/// Moves `amount` base units of the prize mint from the funder's token account into escrow.
pub fn fund_usdc_prize_ix(
    program_id: &Pubkey,
    tournament_id: u64,
    funder: &Pubkey,
    mint: &Pubkey,
    amount: u64,
) -> Instruction {
    let mut data = anchor_discriminator("fund_usdc_prize").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend_from_slice(&amount.to_le_bytes());
    Instruction {
        program_id: *program_id,
        // Account order matches `FundUsdcPrize`.
        accounts: vec![
            AccountMeta::new(tournament_pda(program_id, tournament_id), false),
            AccountMeta::new_readonly(
                usdc_prize_escrow_authority(program_id, tournament_id),
                false,
            ),
            AccountMeta::new(usdc_prize_escrow(program_id, tournament_id, mint), false),
            AccountMeta::new(associated_token_address(funder, mint), false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new(*funder, true),
            AccountMeta::new_readonly(TOKEN_PROGRAM_ID, false),
            AccountMeta::new_readonly(solana_system_interface::program::id(), false),
        ],
        data,
    }
}

/// Pays every unpaid place its USDC share (and its SOL share, if the
/// tournament has a SOL pool). `winners` must be the unpaid places in order,
/// as [`super::tournament_account::PrizeLedger::unpaid_wallets`] lists them.
pub fn distribute_usdc_prizes_ix(
    program_id: &Pubkey,
    tournament_id: u64,
    cranker: &Pubkey,
    mint: &Pubkey,
    winners: &[Pubkey],
) -> Instruction {
    let escrow_pda = Pubkey::find_program_address(
        &[TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        program_id,
    )
    .0;
    let mut data = anchor_discriminator("distribute_usdc_prizes").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());

    // Account order matches `DistributeUsdcPrizes`; then a [wallet, token account] pair per place.
    let mut accounts = vec![
        AccountMeta::new(tournament_pda(program_id, tournament_id), false),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new_readonly(
            usdc_prize_escrow_authority(program_id, tournament_id),
            false,
        ),
        AccountMeta::new(usdc_prize_escrow(program_id, tournament_id, mint), false),
        AccountMeta::new_readonly(*mint, false),
        AccountMeta::new_readonly(*cranker, true),
        AccountMeta::new_readonly(TOKEN_PROGRAM_ID, false),
    ];
    for winner in winners {
        accounts.push(AccountMeta::new(*winner, false));
        accounts.push(AccountMeta::new(
            associated_token_address(winner, mint),
            false,
        ));
    }
    Instruction {
        program_id: *program_id,
        accounts,
        data,
    }
}

/// Marks a completed tournament whose places are all paid as closed. Its SOL
/// escrow account closes into the treasury vault. Required before an unawarded
/// USDC remainder can go back to the sponsor.
pub fn close_tournament_ix(
    program_id: &Pubkey,
    tournament_id: u64,
    authority: &Pubkey,
) -> Instruction {
    let escrow_pda = Pubkey::find_program_address(
        &[TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        program_id,
    )
    .0;
    let treasury_vault = Pubkey::find_program_address(&[b"treasury_vault"], program_id).0;
    let mut data = anchor_discriminator("close_tournament").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    Instruction {
        program_id: *program_id,
        // Account order matches `CloseTournament`.
        accounts: vec![
            AccountMeta::new(tournament_pda(program_id, tournament_id), false),
            AccountMeta::new(escrow_pda, false),
            AccountMeta::new(treasury_vault, false),
            AccountMeta::new_readonly(solana_system_interface::program::id(), false),
            AccountMeta::new(*authority, true),
        ],
        data,
    }
}

/// Sends whatever is left in the USDC escrow of a closed or cancelled
/// tournament back to `recipient`, which must be the sponsor that funded it.
pub fn return_usdc_prize_remainder_ix(
    program_id: &Pubkey,
    tournament_id: u64,
    caller: &Pubkey,
    mint: &Pubkey,
    recipient: &Pubkey,
) -> Instruction {
    let mut data = anchor_discriminator("return_usdc_prize_remainder").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    Instruction {
        program_id: *program_id,
        // Account order matches `ReturnUsdcPrizeRemainder`.
        accounts: vec![
            AccountMeta::new_readonly(tournament_pda(program_id, tournament_id), false),
            AccountMeta::new_readonly(
                usdc_prize_escrow_authority(program_id, tournament_id),
                false,
            ),
            AccountMeta::new(usdc_prize_escrow(program_id, tournament_id, mint), false),
            AccountMeta::new(associated_token_address(recipient, mint), false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(*caller, true),
            AccountMeta::new_readonly(TOKEN_PROGRAM_ID, false),
        ],
        data,
    }
}

/// Parses a decimal USDC amount ("500", "12.5") into base units, refusing
/// more than six decimals, zero and overflow.
pub fn parse_usdc_amount(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() && fraction.is_empty() {
        return Err("Enter an amount".into());
    }
    if !whole.chars().all(|c| c.is_ascii_digit()) || !fraction.chars().all(|c| c.is_ascii_digit()) {
        return Err("Amount must be a number".into());
    }
    if fraction.len() > usize::from(USDC_DECIMALS) {
        return Err("USDC has at most 6 decimal places".into());
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole
            .parse()
            .map_err(|_| "Amount is too large".to_string())?
    };
    let mut padded = fraction.to_string();
    while padded.len() < usize::from(USDC_DECIMALS) {
        padded.push('0');
    }
    let fraction: u64 = padded
        .parse()
        .map_err(|_| "Amount must be a number".to_string())?;
    let units = whole
        .checked_mul(10u64.pow(u32::from(USDC_DECIMALS)))
        .and_then(|units| units.checked_add(fraction))
        .ok_or_else(|| "Amount is too large".to_string())?;
    if units == 0 {
        return Err("Amount must be more than zero".into());
    }
    Ok(units)
}

/// Formats base units as a USDC amount without trailing zeros ("500", "12.5").
pub fn format_usdc_amount(units: u64) -> String {
    let scale = 10u64.pow(u32::from(USDC_DECIMALS));
    let whole = units / scale;
    let fraction = units % scale;
    if fraction == 0 {
        return whole.to_string();
    }
    let fraction = format!("{fraction:06}");
    format!("{whole}.{}", fraction.trim_end_matches('0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usdc_amounts_round_trip_through_base_units() {
        assert_eq!(parse_usdc_amount("500"), Ok(500_000_000));
        assert_eq!(parse_usdc_amount("12.5"), Ok(12_500_000));
        assert_eq!(parse_usdc_amount("0.000001"), Ok(1));
        assert_eq!(parse_usdc_amount(" 1. "), Ok(1_000_000));
        assert!(parse_usdc_amount("0").is_err());
        assert!(parse_usdc_amount("1.0000001").is_err());
        assert!(parse_usdc_amount("-1").is_err());
        assert!(parse_usdc_amount("abc").is_err());
        assert!(parse_usdc_amount("99999999999999999999").is_err());
        assert_eq!(format_usdc_amount(500_000_000), "500");
        assert_eq!(format_usdc_amount(12_500_000), "12.5");
        assert_eq!(format_usdc_amount(1), "0.000001");
    }

    #[test]
    fn the_token_account_address_matches_the_spl_derivation() {
        // A wallet's USDC account address as explorers and wallets show it.
        let owner = solana_sdk::pubkey!("C1vn2MT7tZotZPjUJQDf9oo3dpZZ2tr7NxYLg8jTYgkw");
        let derived = associated_token_address(&owner, &DEVNET_USDC_MINT);
        let expected = Pubkey::find_program_address(
            &[
                owner.as_ref(),
                TOKEN_PROGRAM_ID.as_ref(),
                DEVNET_USDC_MINT.as_ref(),
            ],
            &ASSOCIATED_TOKEN_PROGRAM_ID,
        )
        .0;
        assert_eq!(derived, expected);
    }

    #[test]
    fn instructions_carry_the_accounts_their_handlers_expect() {
        let program = Pubkey::new_unique();
        let funder = Pubkey::new_unique();
        let fund = fund_usdc_prize_ix(&program, 7, &funder, &DEVNET_USDC_MINT, 5);
        assert_eq!(fund.accounts.len(), 8);
        assert_eq!(fund.data.len(), 8 + 8 + 8);
        assert!(fund.accounts[5].is_signer && fund.accounts[5].pubkey == funder);
        assert_eq!(
            fund.accounts[3].pubkey,
            associated_token_address(&funder, &DEVNET_USDC_MINT)
        );

        let winners = [Pubkey::new_unique(), Pubkey::new_unique()];
        let pay = distribute_usdc_prizes_ix(&program, 7, &funder, &DEVNET_USDC_MINT, &winners);
        assert_eq!(pay.accounts.len(), 7 + 4);
        assert_eq!(pay.accounts[7].pubkey, winners[0]);
        assert_eq!(
            pay.accounts[8].pubkey,
            associated_token_address(&winners[0], &DEVNET_USDC_MINT)
        );

        let sponsor = Pubkey::new_unique();
        let set = set_usdc_prize_sponsor_ix(&program, 7, &funder, &sponsor);
        assert_eq!(&set.data[16..], sponsor.as_ref());
    }
}
