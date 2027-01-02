use solana_sdk::pubkey::Pubkey;

pub const STATUS_PENDING: u8 = 0;
pub const STATUS_WAITING_FOR_OPPONENT: u8 = 1;
pub const STATUS_ACTIVE: u8 = 2;
pub const STATUS_INACTIVE: u8 = 3;
pub const STATUS_DISPUTED: u8 = 4;
pub const STATUS_FINISHED: u8 = 5;
pub const STATUS_SETTLED: u8 = 6;
pub const STATUS_EXPIRED: u8 = 7;
pub const STATUS_CANCELLED: u8 = 8;

pub const RESULT_NONE: u8 = 0;
pub const RESULT_WINNER: u8 = 1;
pub const RESULT_DRAW: u8 = 2;

#[derive(Debug, Clone)]
pub struct GameAccount {
    pub game_id: u64,
    pub white: Pubkey,
    pub black: Pubkey,
    pub status: u8,
    pub last_move_timestamp: i64,
    pub fees_advanced: u64,
    pub fee_payer: Pubkey,
    pub result_tag: u8,
    pub winner: Option<Pubkey>,
    pub move_count: u16,
    pub halfmove_clock: u16,
    pub turn: u16,
    pub created_at: i64,
    pub updated_at: i64,
    pub wager_amount: u64,
    /// The stake is in USDC units. `false`: a game from before USDC, staked in lamports.
    pub staked_in_usdc: bool,
    pub country_fee: u64,
    pub base_time_seconds: u64,
    pub increment_seconds: u16,
    pub is_delegated: bool,
    pub tournament_id: Option<u64>,
    pub nonce: u64,
}

pub const WAGER_IDLE_SECS: i64 = 30 * 60;

impl GameAccount {
    /// Who gets the deposit of the game's USDC escrow back; `None` when it has none.
    pub fn usdc_deposit_to(&self) -> Option<&Pubkey> {
        self.staked_in_usdc.then_some(&self.fee_payer)
    }

    /// What each player staked.
    pub fn stake(&self) -> crate::signing::stake::Stake {
        use crate::signing::stake::Stake;
        match (self.wager_amount, self.staked_in_usdc) {
            (0, _) => Stake::NONE,
            (units, true) => Stake::usdc(units),
            (lamports, false) => Stake::sol(lamports),
        }
    }

    /// What the winner gets, or each player after a draw: the pot less our fee.
    pub fn payout_units(&self) -> u64 {
        match self.result_tag {
            RESULT_WINNER | RESULT_DRAW => crate::signing::stake::payout_units(
                self.stake(),
                self.country_fee,
                self.result_tag == RESULT_WINNER,
            ),
            _ => 0,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.status == STATUS_FINISHED
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self.status, STATUS_SETTLED | STATUS_EXPIRED)
    }

    pub fn timeout_due(&self, now: i64) -> bool {
        let elapsed = now.saturating_sub(self.updated_at);
        let window = self.timeout_claimable_after_secs();
        if self.wager_amount > 0 && self.base_time_seconds == 0 && self.move_count > 0 {
            elapsed >= window
        } else {
            elapsed > window
        }
    }

    /// Seconds without a move after which `claim_timeout` is worth submitting.
    /// The program decides; this only schedules attempts. A timed game is never
    /// claimed before the side to move's largest possible clock (base time plus
    /// every increment it can have earned) has run out, so a slow but legal
    /// think is never forfeited.
    pub fn timeout_claimable_after_secs(&self) -> i64 {
        const ZERO_MOVE_WINDOW_SECS: i64 = 90;
        const MIN_TIMED_WINDOW_SECS: i64 = 90;
        const UNTIMED_WINDOW_SECS: i64 = 86_400;
        if self.move_count == 0 {
            return ZERO_MOVE_WINDOW_SECS;
        }
        if self.base_time_seconds == 0 {
            return if self.wager_amount > 0 {
                WAGER_IDLE_SECS
            } else {
                UNTIMED_WINDOW_SECS
            };
        }
        let moves_by_side_to_move = u64::from(self.move_count / 2);
        let max_clock = self.base_time_seconds.saturating_add(
            u64::from(self.increment_seconds).saturating_mul(moves_by_side_to_move),
        );
        i64::try_from(max_clock)
            .unwrap_or(i64::MAX)
            .max(MIN_TIMED_WINDOW_SECS)
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let slice = self.data.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.take(n).map(|_| ())
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn bool(&mut self) -> Option<bool> {
        self.u8().map(|b| b != 0)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn pubkey(&mut self) -> Option<Pubkey> {
        Pubkey::try_from(self.take(32)?).ok()
    }
}

pub fn parse(data: &[u8]) -> Option<GameAccount> {
    let mut r = Reader::new(data);

    r.skip(8)?; // Anchor discriminator
    let game_id = r.u64()?;
    let white = r.pubkey()?;
    let black = r.pubkey()?;
    let status = r.u8()?;
    let last_move_timestamp = r.i64()?;
    let fees_advanced = r.u64()?;
    let fee_payer = r.pubkey()?;

    let result_tag = r.u8()?;
    let winner = match result_tag {
        RESULT_WINNER => Some(r.pubkey()?),
        RESULT_NONE | RESULT_DRAW => None,
        // An unrecognised tag means the layout assumption is broken; every
        // subsequent offset would be guesswork.
        _ => return None,
    };

    r.skip(68)?; // board_state
    let move_count = r.u16()?;
    // The field the old parsers dropped. Its absence shifted everything below
    // by two bytes.
    let halfmove_clock = r.u16()?;
    let turn = r.u16()?;
    let created_at = r.i64()?;
    let updated_at = r.i64()?;
    let wager_amount = r.u64()?;

    // wager_token: Option<Pubkey>. The program takes stakes in USDC only.
    let staked_in_usdc = match r.u8()? {
        0 => false,
        1 => {
            r.skip(32)?;
            true
        }
        _ => return None,
    };

    r.skip(1)?; // game_type
    r.skip(1)?; // match_type
    let country_fee = r.u64()?;
    let base_time_seconds = r.u64()?;
    let increment_seconds = r.u16()?;
    r.skip(1)?; // bump
    let is_delegated = r.bool()?;

    let tournament_id = match r.u8()? {
        0 => None,
        1 => Some(r.u64()?),
        _ => return None,
    };

    let nonce = r.u64()?;

    // Consume the final Option<Pubkey> tag to reject accounts truncated after nonce.
    match r.u8()? {
        0 => {}
        1 => r.skip(32)?,
        _ => return None,
    }

    Some(GameAccount {
        game_id,
        white,
        black,
        status,
        last_move_timestamp,
        fees_advanced,
        fee_payer,
        result_tag,
        winner,
        move_count,
        halfmove_clock,
        turn,
        created_at,
        updated_at,
        wager_amount,
        staked_in_usdc,
        country_fee,
        base_time_seconds,
        increment_seconds,
        is_delegated,
        tournament_id,
        nonce,
    })
}

/// Size of the versioned FIDE extension appended to a Game account
/// (`programs/xfchess-game/src/fide`): 66 header bytes + 151 positions of 34.
const FIDE_EXTENSION_SIZE: usize = 66 + 151 * 34;
const FIDE_MAGIC: &[u8; 8] = b"XFIDE001";

/// Why a finished game ended, from the FIDE extension. `None` for a legacy
/// account (no extension) or a game that has not ended. The names are the
/// stable, typed reasons stored with results; never parse a free-text label.
pub fn termination_reason(data: &[u8]) -> Option<&'static str> {
    let start = data.len().checked_sub(FIDE_EXTENSION_SIZE)?;
    let tail = data.get(start..)?;
    if tail.get(..8)? != FIDE_MAGIC {
        return None;
    }
    Some(match *tail.get(10)? {
        0 => return None,
        1 => "checkmate",
        2 => "stalemate",
        3 => "dead_position",
        4 => "threefold_claim",
        5 => "fifty_move_claim",
        6 => "fivefold_repetition",
        7 => "seventy_five_moves",
        8 => "agreement",
        9 => "resignation",
        10 => "resignation_without_possible_mate",
        11 => "flag_fall",
        12 => "flag_fall_without_possible_mate",
        _ => return None,
    })
}

/// Game account bytes in the on-chain layout, for tests of code that reads them.
#[cfg(test)]
pub(crate) mod test_data {
    use solana_sdk::pubkey::Pubkey;

    #[allow(
        clippy::too_many_arguments,
        reason = "one argument per field the tests vary"
    )]
    pub(crate) fn game_data(
        white: Pubkey,
        black: Pubkey,
        status: u8,
        winner: Option<Pubkey>,
        result_tag: u8,
        wager_token: Option<Pubkey>,
        is_delegated: bool,
        tournament_id: Option<u64>,
        updated_at: i64,
    ) -> Vec<u8> {
        let mut d = vec![0u8; 8]; // discriminator
        d.extend_from_slice(&42u64.to_le_bytes()); // game_id
        d.extend_from_slice(white.as_ref());
        d.extend_from_slice(black.as_ref());
        d.push(status);
        d.extend_from_slice(&0i64.to_le_bytes()); // last_move_timestamp
        d.extend_from_slice(&0u64.to_le_bytes()); // fees_advanced
        d.extend_from_slice(Pubkey::new_unique().as_ref()); // fee_payer
        d.push(result_tag);
        if let Some(w) = winner {
            d.extend_from_slice(w.as_ref());
        }
        d.extend_from_slice(&[0u8; 68]); // board_state
        d.extend_from_slice(&10u16.to_le_bytes()); // move_count

        // Include halfmove_clock to keep the fixture aligned with the on-chain layout.
        d.extend_from_slice(&0u16.to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes()); // turn (u16)
        d.extend_from_slice(&0i64.to_le_bytes()); // created_at
        d.extend_from_slice(&updated_at.to_le_bytes());
        d.extend_from_slice(&1_000u64.to_le_bytes()); // wager_amount
        match wager_token {
            Some(m) => {
                d.push(1);
                d.extend_from_slice(m.as_ref());
            }
            None => d.push(0),
        }
        d.push(0); // game_type
        d.push(1); // match_type
        d.extend_from_slice(&0u64.to_le_bytes()); // country_fee
        d.extend_from_slice(&300u64.to_le_bytes()); // base_time_seconds
        d.extend_from_slice(&2u16.to_le_bytes()); // increment_seconds
        d.push(254); // bump
        d.push(if is_delegated { 1 } else { 0 });
        match tournament_id {
            Some(tid) => {
                d.push(1);
                d.extend_from_slice(&tid.to_le_bytes());
            }
            None => d.push(0),
        }
        d.extend_from_slice(&7u64.to_le_bytes()); // nonce
        d.push(0); // draw_offered_by = None
        d
    }
}

#[cfg(test)]
mod fide_tail_tests {
    use super::*;

    fn account_with_tail(reason: u8) -> Vec<u8> {
        let mut data = vec![7u8; 600];
        let mut tail = vec![0u8; FIDE_EXTENSION_SIZE];
        tail[..8].copy_from_slice(FIDE_MAGIC);
        tail[10] = reason;
        data.extend_from_slice(&tail);
        data
    }

    #[test]
    fn reads_the_typed_reason_from_the_extension() {
        assert_eq!(
            termination_reason(&account_with_tail(4)),
            Some("threefold_claim")
        );
        assert_eq!(
            termination_reason(&account_with_tail(12)),
            Some("flag_fall_without_possible_mate")
        );
        assert_eq!(termination_reason(&account_with_tail(0)), None);
        assert_eq!(termination_reason(&account_with_tail(99)), None);
    }

    #[test]
    fn a_legacy_or_short_account_has_no_reason() {
        assert_eq!(termination_reason(&vec![7u8; 700]), None);
        assert_eq!(termination_reason(&[]), None);
        assert_eq!(
            termination_reason(&vec![0u8; FIDE_EXTENSION_SIZE - 1]),
            None
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;

    struct Builder {
        out: Vec<u8>,
    }

    impl Builder {
        fn new() -> Self {
            Self {
                out: vec![0u8; 8], // discriminator
            }
        }
        fn u8(mut self, v: u8) -> Self {
            self.out.push(v);
            self
        }
        fn u16(mut self, v: u16) -> Self {
            self.out.extend_from_slice(&v.to_le_bytes());
            self
        }
        fn u64(mut self, v: u64) -> Self {
            self.out.extend_from_slice(&v.to_le_bytes());
            self
        }
        fn i64(mut self, v: i64) -> Self {
            self.out.extend_from_slice(&v.to_le_bytes());
            self
        }
        fn key(mut self, k: &Pubkey) -> Self {
            self.out.extend_from_slice(k.as_ref());
            self
        }
        fn zeros(mut self, n: usize) -> Self {
            self.out.extend(std::iter::repeat_n(0u8, n));
            self
        }
    }

    fn sample() -> (Vec<u8>, Pubkey, Pubkey, Pubkey) {
        let white = Pubkey::new_unique();
        let black = Pubkey::new_unique();
        let payer = Pubkey::new_unique();
        let bytes = Builder::new()
            .u64(42) // game_id
            .key(&white)
            .key(&black)
            .u8(STATUS_ACTIVE)
            .i64(1_700_000_000) // last_move_timestamp
            .u64(123_456) // fees_advanced
            .key(&payer)
            .u8(RESULT_NONE)
            .zeros(68) // board_state
            .u16(9) // move_count
            .u16(4) // halfmove_clock
            .u16(10) // turn
            .i64(1_699_000_000) // created_at
            .i64(1_700_000_001) // updated_at
            .u64(50_000_000) // wager_amount
            .u8(0) // wager_token = None
            .u8(0) // game_type
            .u8(1) // match_type
            .u64(7_777) // country_fee
            .u64(300) // base_time_seconds
            .u16(2) // increment_seconds
            .u8(255) // bump
            .u8(1) // is_delegated = true
            .u8(0) // tournament_id = None
            .u64(9) // nonce
            .u8(0) // draw_offered_by = None
            .out;
        (bytes, white, black, payer)
    }

    #[test]
    fn timeout_is_never_claimable_while_the_mover_could_have_time() -> anyhow::Result<()> {
        let (bytes, ..) = sample();
        let mut g = parse(&bytes).context("decode")?;
        // 300s base, 2s increment, 9 plies: black to move has made 4 moves.
        assert_eq!(g.timeout_claimable_after_secs(), 300 + 2 * 4);
        g.move_count = 0;
        assert_eq!(g.timeout_claimable_after_secs(), 90);
        g.move_count = 9;
        g.base_time_seconds = 0;
        g.wager_amount = 0;
        assert_eq!(g.timeout_claimable_after_secs(), 86_400);
        g.wager_amount = 1;
        assert!(!g.timeout_due(g.updated_at + 1799));
        assert!(g.timeout_due(g.updated_at + 1800));
        g.base_time_seconds = 30;
        g.increment_seconds = 0;
        assert_eq!(g.timeout_claimable_after_secs(), 90);
        g.base_time_seconds = u64::MAX;
        assert_eq!(g.timeout_claimable_after_secs(), i64::MAX);
        Ok(())
    }

    #[test]
    fn decodes_every_field() -> anyhow::Result<()> {
        let (bytes, white, black, payer) = sample();
        let g = parse(&bytes).context("a well-formed account must decode")?;

        assert_eq!(g.game_id, 42);
        assert_eq!(g.white, white);
        assert_eq!(g.black, black);
        assert_eq!(g.fee_payer, payer);
        assert_eq!(g.status, STATUS_ACTIVE);
        assert_eq!(g.fees_advanced, 123_456);
        assert_eq!(g.move_count, 9);
        assert_eq!(g.halfmove_clock, 4);
        assert_eq!(g.turn, 10);
        assert_eq!(g.created_at, 1_699_000_000);
        assert_eq!(g.updated_at, 1_700_000_001);
        assert_eq!(g.wager_amount, 50_000_000);
        assert_eq!(g.country_fee, 7_777);
        assert_eq!(g.base_time_seconds, 300);
        assert_eq!(g.increment_seconds, 2);
        assert!(g.is_delegated);
        assert_eq!(g.tournament_id, None);
        assert_eq!(g.nonce, 9);
        Ok(())
    }

    #[test]
    fn offsets_match_the_on_chain_layout() -> anyhow::Result<()> {
        const WAGER_ABS_OFFSET: usize = 8 + 212;

        let (mut bytes, ..) = sample();
        let marker: u64 = 0x1122_3344_5566_7788;
        bytes[WAGER_ABS_OFFSET..WAGER_ABS_OFFSET + 8].copy_from_slice(&marker.to_le_bytes());

        let g = parse(&bytes).context("decode")?;
        assert_eq!(
            g.wager_amount, marker,
            "wager_amount must sit at 8 + 212, matching the program's pinned test and the \
             client's WAGER_OFFSET in src/multiplayer/solana/lobby.rs"
        );
        Ok(())
    }

    #[test]
    fn decodes_a_winner_and_a_tournament_id() -> anyhow::Result<()> {
        let winner = Pubkey::new_unique();
        let white = Pubkey::new_unique();
        let bytes = Builder::new()
            .u64(7)
            .key(&white)
            .key(&Pubkey::new_unique())
            .u8(STATUS_FINISHED)
            .i64(0)
            .u64(0)
            .key(&Pubkey::new_unique())
            .u8(RESULT_WINNER)
            .key(&winner)
            .zeros(68)
            .u16(30)
            .u16(0)
            .u16(31)
            .i64(0)
            .i64(0)
            .u64(1_000)
            .u8(0)
            .u8(0)
            .u8(1)
            .u64(10)
            .u64(600)
            .u16(5)
            .u8(254)
            .u8(0)
            .u8(1) // tournament_id = Some
            .u64(88)
            .u64(30) // nonce
            .u8(0)
            .out;

        let g = parse(&bytes).context("decode")?;
        assert_eq!(g.winner, Some(winner));
        assert_eq!(g.tournament_id, Some(88));
        assert_eq!(g.nonce, 30);
        assert!(g.is_finished());
        Ok(())
    }

    #[test]
    fn refuses_truncated_and_malformed_accounts() {
        let (bytes, ..) = sample();
        for cut in [0, 8, 100, bytes.len() - 1] {
            assert!(
                parse(&bytes[..cut]).is_none(),
                "a {cut}-byte account must not decode"
            );
        }

        let mut bad_tag = bytes.clone();
        bad_tag[129] = 9; // impossible GameResult discriminant
        assert!(
            parse(&bad_tag).is_none(),
            "an unrecognised enum tag must fail rather than guess subsequent offsets"
        );
    }
}
