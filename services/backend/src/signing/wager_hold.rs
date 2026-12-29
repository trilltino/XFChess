//! Fair play for wagers (anti-cheat plan, section 4.6 step B). A finished wager waits
//! on chain before anyone may settle it. During the wait the server pays a clean game at
//! once with the review key, holds a game the analysis sent for review or flagged, and
//! otherwise lets the wait run out, after which anyone may settle. A held game waits for
//! an admin's decision; one nobody decides pays its original result after the dispute
//! time, which the settlement worker ends.

use crate::signing::fair_play::GameCheck;
use crate::signing::stake::{column, Stake};
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Keypair;
use sqlx::SqlitePool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The settings that decide the wait, read from the program's settings account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WagerWait {
    pub review: Option<Pubkey>,
    pub wait_secs: i64,
    /// Stakes below this do not wait, in USDC units.
    pub min_units: u64,
}

impl WagerWait {
    /// What the program did before the wait existed.
    pub const NONE: WagerWait = WagerWait {
        review: None,
        wait_secs: 0,
        min_units: 0,
    };

    /// Reads the settings account. Its layout: 8-byte discriminator, six keys, eight
    /// 8-byte numbers, the bump, then the review key, the wait and the threshold.
    pub fn parse(data: &[u8]) -> Option<WagerWait> {
        const REVIEW: usize = 8 + 6 * 32 + 8 * 8 + 1;
        let review: [u8; 32] = data.get(REVIEW..REVIEW + 32)?.try_into().ok()?;
        let wait = i64::from_le_bytes(data.get(REVIEW + 32..REVIEW + 40)?.try_into().ok()?);
        let min = u64::from_le_bytes(data.get(REVIEW + 40..REVIEW + 48)?.try_into().ok()?);
        let review = Pubkey::new_from_array(review);
        Some(WagerWait {
            review: (review != Pubkey::default()).then_some(review),
            wait_secs: wait,
            min_units: min,
        })
    }

    /// Whether a finished wager with this stake per player waits, as the program decides it.
    /// The amount as the game account holds it: the program compares it as it stands.
    pub fn waits(&self, wager: u64) -> bool {
        self.wait_secs > 0 && wager > 0 && wager >= self.min_units
    }

    pub fn ends(&self, finished_at: i64) -> i64 {
        finished_at.saturating_add(self.wait_secs.max(0))
    }
}

/// What the settlement worker does with a finished wager now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WagerStep {
    /// Settle without the review key: no wait applies, or it is over.
    Pay,
    /// Settle at once with the review key's signature.
    PayChecked,
    /// Hold the game with the review key so a person decides.
    Hold,
    /// Nothing yet: the wait runs.
    Wait,
}

/// The step for a finished wager. `decided` means an admin decided a hold on it, which
/// makes the result final. `reported` means a player reported the opponent of this game: a
/// clean check then no longer pays early, so a person can look before the wait ends.
#[allow(clippy::too_many_arguments)]
pub fn wager_step(
    wait: &WagerWait,
    wager: u64,
    finished_at: i64,
    now: i64,
    check: &GameCheck,
    reported: bool,
    decided: bool,
    have_review_key: bool,
) -> WagerStep {
    if !wait.waits(wager) || now >= wait.ends(finished_at) {
        return WagerStep::Pay;
    }
    if !have_review_key {
        return WagerStep::Wait;
    }
    if decided {
        return WagerStep::PayChecked;
    }
    match check {
        GameCheck::Clean if reported => WagerStep::Wait,
        GameCheck::Clean => WagerStep::PayChecked,
        GameCheck::Review | GameCheck::Flag { .. } | GameCheck::Case { .. } => WagerStep::Hold,
        // Not checked yet, not checkable, or too short: paid when the wait ends.
        GameCheck::Pending | GameCheck::NotChecked { .. } | GameCheck::TooShort { .. } => {
            WagerStep::Wait
        }
    }
}

/// The review key, from `REVIEW_AUTHORITY_KEYPAIR` (a file path or the key itself).
pub fn review_keypair() -> Option<Keypair> {
    let value = std::env::var("REVIEW_AUTHORITY_KEYPAIR").ok()?;
    match crate::signing::load_keypair_from_env_value(&value) {
        Ok(key) => Some(key),
        Err(e) => {
            tracing::error!("[wager-hold] REVIEW_AUTHORITY_KEYPAIR is set but invalid: {e}");
            None
        }
    }
}

static CACHED: Mutex<Option<(Instant, WagerWait)>> = Mutex::new(None);

/// The on-chain settings, read at most every five minutes. `None` when they cannot be
/// read: the caller then does nothing that depends on them.
pub fn wager_wait(rpc_url: &str, program_id: &Pubkey) -> Option<WagerWait> {
    if let Ok(guard) = CACHED.lock() {
        if let Some((at, wait)) = *guard {
            if at.elapsed() < Duration::from_secs(300) {
                return Some(wait);
            }
        }
    }
    let rpc = crate::signing::solana::make_rpc(rpc_url).ok()?;
    let account = rpc
        .get_account(&crate::signing::solana::config_pda(program_id))
        .ok()?;
    let wait = WagerWait::parse(&account.data)?;
    if let Ok(mut guard) = CACHED.lock() {
        *guard = Some((Instant::now(), wait));
    }
    Some(wait)
}

/// A held wager, as the admin panel lists it.
#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct HeldWager {
    pub game_id: String,
    pub white: String,
    pub black: String,
    pub winner: Option<String>,
    /// "USDC", or "SOL" for a wager from before USDC, whose `stake_units` is zero.
    pub currency: String,
    pub stake_units: i64,
    pub reason: String,
    pub held_at: i64,
    pub hold_sig: Option<String>,
    pub decision: Option<String>,
    pub decided_at: Option<i64>,
}

/// A hold that landed on chain.
pub struct NewHold<'a> {
    pub game_id: u64,
    pub white: &'a str,
    pub black: &'a str,
    pub winner: Option<&'a str>,
    pub stake: Stake,
    pub reason: &'a str,
    pub sig: &'a str,
}

pub async fn record_hold(pool: &SqlitePool, hold: NewHold<'_>) -> Result<(), sqlx::Error> {
    let NewHold {
        game_id,
        white,
        black,
        winner,
        stake,
        reason,
        sig,
    } = hold;
    sqlx::query(
        "INSERT OR IGNORE INTO wager_holds
             (game_id, white, black, winner, wager_lamports, currency, stake_units, reason,
              held_at, hold_sig)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, strftime('%s','now'), ?)",
    )
    .bind(game_id.to_string())
    .bind(white)
    .bind(black)
    .bind(winner)
    .bind(column(stake.lamports()))
    .bind(stake.currency().as_str())
    .bind(column(stake.usdc_units()))
    .bind(reason)
    .bind(sig)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn record_decision(
    pool: &SqlitePool,
    game_id: u64,
    decision: &str,
    note: &str,
    sig: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wager_holds SET decision = ?, decision_note = ?, decided_at = strftime('%s','now'),
                decision_sig = ?
         WHERE game_id = ?",
    )
    .bind(decision)
    .bind(note)
    .bind(sig)
    .bind(game_id.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get(pool: &SqlitePool, game_id: u64) -> Result<Option<HeldWager>, sqlx::Error> {
    sqlx::query_as(
        "SELECT game_id, white, black, winner, currency, stake_units, reason, held_at, hold_sig,
                decision, decided_at
         FROM wager_holds WHERE game_id = ?",
    )
    .bind(game_id.to_string())
    .fetch_optional(pool)
    .await
}

/// Whether an admin decided this game's hold.
pub async fn decided(pool: &SqlitePool, game_id: u64) -> Result<bool, sqlx::Error> {
    Ok(get(pool, game_id)
        .await?
        .is_some_and(|hold| hold.decided_at.is_some()))
}

pub async fn undecided(pool: &SqlitePool) -> Result<Vec<HeldWager>, sqlx::Error> {
    sqlx::query_as(
        "SELECT game_id, white, black, winner, currency, stake_units, reason, held_at, hold_sig,
                decision, decided_at
         FROM wager_holds WHERE decided_at IS NULL ORDER BY held_at ASC",
    )
    .fetch_all(pool)
    .await
}

/// A hold record's expiry, from the on-chain record's bytes: discriminator, game id,
/// challenger, reason, evidence, status, resolved_by, resolution, created_at, expires_at.
/// Returns the status byte and the expiry.
pub fn parse_dispute_record(data: &[u8]) -> Option<(u8, i64)> {
    let mut at = 8 + 8 + 32;
    let reason_len = u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
    at += 4 + reason_len + 32;
    let status = *data.get(at)?;
    at += 1;
    at += match *data.get(at)? {
        0 => 1,
        _ => 33,
    };
    let resolution_len = u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
    at += 4 + resolution_len + 8;
    let expires_at = i64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?);
    Some((status, expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: WagerWait = WagerWait {
        review: None,
        wait_secs: 86_400,
        min_units: 0,
    };

    fn step(check: GameCheck, now: i64) -> WagerStep {
        wager_step(&WAIT, 1_000_000, 1_000, now, &check, false, false, true)
    }

    #[test]
    fn a_clean_game_is_paid_at_once_and_a_suspicious_one_held() {
        assert_eq!(step(GameCheck::Clean, 1_100), WagerStep::PayChecked);
        assert_eq!(step(GameCheck::Review, 1_100), WagerStep::Hold);
        assert_eq!(
            step(
                GameCheck::Case {
                    kind: "linked_players".into()
                },
                1_100
            ),
            WagerStep::Hold
        );
        assert_eq!(
            step(GameCheck::Flag { wallets: vec![] }, 1_100),
            WagerStep::Hold
        );
    }

    #[test]
    fn an_unchecked_game_is_paid_when_the_wait_ends() {
        assert_eq!(step(GameCheck::Pending, 1_100), WagerStep::Wait);
        assert_eq!(
            step(GameCheck::NotChecked { reason: "x".into() }, 1_100),
            WagerStep::Wait
        );
        assert_eq!(
            step(GameCheck::TooShort { plies: 4 }, 1_100),
            WagerStep::Wait
        );
        assert_eq!(step(GameCheck::Pending, 1_000 + 86_400), WagerStep::Pay);
    }

    #[test]
    fn without_a_wait_or_a_review_key_nothing_is_paid_early() {
        let none = WagerWait::NONE;
        assert_eq!(
            wager_step(
                &none,
                1_000_000,
                1_000,
                1_001,
                &GameCheck::Review,
                false,
                false,
                true
            ),
            WagerStep::Pay
        );
        assert_eq!(
            wager_step(
                &WAIT,
                1_000_000,
                1_000,
                1_100,
                &GameCheck::Clean,
                false,
                false,
                false
            ),
            WagerStep::Wait
        );
        assert_eq!(
            wager_step(
                &WAIT,
                1_000_000,
                1_000,
                1_100,
                &GameCheck::Flag { wallets: vec![] },
                false,
                true,
                true
            ),
            WagerStep::PayChecked
        );
    }

    #[test]
    fn a_reported_clean_game_waits_but_never_past_the_wait() {
        let step = |check: GameCheck, now: i64, decided: bool| {
            wager_step(&WAIT, 1_000_000, 1_000, now, &check, true, decided, true)
        };
        assert_eq!(step(GameCheck::Clean, 1_100, false), WagerStep::Wait);
        assert_eq!(step(GameCheck::Clean, 1_100, true), WagerStep::PayChecked);
        assert_eq!(step(GameCheck::Review, 1_100, false), WagerStep::Hold);
        assert_eq!(
            step(GameCheck::Clean, 1_000 + 86_400, false),
            WagerStep::Pay
        );
    }

    #[test]
    fn stakes_under_the_threshold_do_not_wait() {
        let wait = WagerWait {
            min_units: 5_000_000,
            ..WAIT
        };
        assert_eq!(
            wager_step(
                &wait,
                1_000_000,
                1_000,
                1_001,
                &GameCheck::Review,
                false,
                false,
                true
            ),
            WagerStep::Pay
        );
    }

    #[test]
    fn the_settings_account_is_read_where_the_program_writes_it() {
        let mut data = vec![0u8; 8 + 6 * 32 + 8 * 8 + 1 + 48 + 16];
        let review = Pubkey::new_unique();
        let at = 8 + 6 * 32 + 8 * 8 + 1;
        data[at..at + 32].copy_from_slice(review.as_ref());
        data[at + 32..at + 40].copy_from_slice(&86_400i64.to_le_bytes());
        data[at + 40..at + 48].copy_from_slice(&7u64.to_le_bytes());
        assert_eq!(
            WagerWait::parse(&data),
            Some(WagerWait {
                review: Some(review),
                wait_secs: 86_400,
                min_units: 7
            })
        );
    }

    #[test]
    fn a_dispute_record_gives_its_status_and_expiry() -> anyhow::Result<()> {
        use anchor_lang::AccountSerialize;
        let record = xfchess_game::state::DisputeRecord {
            game_id: 1,
            challenger: Pubkey::new_unique(),
            reason: "fair play review".into(),
            evidence_hash: [3; 32],
            status: xfchess_game::state::DisputeStatus::Pending,
            resolved_by: Some(Pubkey::new_unique()),
            resolution: "abc".into(),
            created_at: 5,
            expires_at: 99,
            resolved_at: None,
            bond_amount: 0,
            bump: 1,
        };
        let mut data = Vec::new();
        record.try_serialize(&mut data)?;
        assert_eq!(parse_dispute_record(&data), Some((0, 99)));
        Ok(())
    }
}
