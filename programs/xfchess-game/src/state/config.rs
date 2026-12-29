use crate::constants::{DEFAULT_MIN_WAGER_USD_CENTS, DEFAULT_PLATFORM_FEE_USD_CENTS};
use anchor_lang::prelude::*;

#[account]
#[derive(Debug)]
pub struct ProgramConfig {
    /// Super-admin authority that can update this config.
    pub authority: Pubkey,
    /// Recipient of platform fees and host treasury.
    pub treasury_authority: Pubkey,
    /// Automated crank / time check authority.
    pub vps_authority: Pubkey,
    /// Arbiter for resolving disputed games.
    pub dispute_authority: Pubkey,
    /// Signer for external rating / ELO link proofs.
    pub link_authority: Pubkey,
    /// KYC / CACF verification authority.
    pub kyc_authority: Pubkey,

    /// Largest stake per player in USDC units, never above `MAX_WAGER_AMOUNT`.
    pub max_wager_amount: u64,
    /// Not used: the smallest stake is `min_wager_usd_cents`. Kept for the account layout.
    pub min_wager_lamports: u64,
    /// Largest platform fee in USDC units, never above `MAX_PLATFORM_FEE_UNITS`.
    pub max_platform_fee_units: u64,
    /// MagicBlock / Ephemeral Rollup session fee in lamports.
    pub er_session_fee_lamports: u64,
    /// Not used: the bond is `DISPUTE_BOND_UNITS`. Kept for the account layout.
    pub dispute_bond_units: u64,
    /// Time-to-live for open disputes before expiration in seconds.
    pub dispute_ttl_secs: i64,
    /// Maximum slot lag tolerated for crank time checks.
    pub crank_max_slot_delay: u64,
    /// Allowed clock jitter for early crank triggers in seconds.
    pub crank_max_seconds_early: i64,

    /// Bump seed for PDA derivation.
    pub bump: u8,
    /// Fair play review key, separate from the everyday server key. It can pay a checked
    /// wager at once, hold one during the wait, decide a held one and remove a player from
    /// an event's prizes. It can never move money to itself or to us. All zeros: unset.
    pub review_authority: Pubkey,
    /// How long a finished wager waits before anyone may settle it. 0: no wait.
    pub wager_settle_wait_secs: i64,
    /// Stakes per player below this, in USDC units, settle without the wait.
    pub wager_wait_min_units: u64,
    /// Smallest stake per player in US cents. 0 (never set): the default.
    pub min_wager_usd_cents: u32,
    /// Platform fee per wagered game in US cents. 0 (never set): the default.
    pub platform_fee_usd_cents: u32,
    /// Reserved space for zero-migration additions.
    pub reserved: [u8; 8],
}

impl ProgramConfig {
    pub const LEN: usize = 8 // discriminator
        + 32 * 6             // 6 pubkeys
        + 8 * 8              // 8 u64/i64 parameters
        + 1                  // bump
        + 32 + 8 + 8         // review key, wager wait, wait threshold
        + 4 + 4              // dollar prices
        + 8; // reserved

    pub fn min_wager_cents(&self) -> u64 {
        u64::from(match self.min_wager_usd_cents {
            0 => DEFAULT_MIN_WAGER_USD_CENTS,
            cents => cents,
        })
    }

    pub fn platform_fee_cents(&self) -> u64 {
        u64::from(match self.platform_fee_usd_cents {
            0 => DEFAULT_PLATFORM_FEE_USD_CENTS,
            cents => cents,
        })
    }

    /// The review key, if one is set.
    pub fn review_key(&self) -> Option<Pubkey> {
        (self.review_authority != Pubkey::default()).then_some(self.review_authority)
    }

    /// Whether a finished wager with this stake per player waits before it can be settled.
    pub fn wager_waits(&self, wager_amount: u64) -> bool {
        self.wager_settle_wait_secs > 0
            && wager_amount > 0
            && wager_amount >= self.wager_wait_min_units
    }

    /// When the wait for a wager that finished at `finished_at` ends.
    pub fn wait_ends(&self, finished_at: i64) -> i64 {
        finished_at.saturating_add(self.wager_settle_wait_secs.max(0))
    }
}
