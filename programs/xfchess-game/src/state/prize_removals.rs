use anchor_lang::prelude::*;

/// Players a person removed from an event's prizes for fair play reasons, before the event
/// was finished. The places close up over them, so their prizes go to the next players.
#[account]
#[derive(InitSpace)]
pub struct PrizeRemovals {
    pub tournament_id: u64,
    #[max_len(10)]
    pub players: Vec<Pubkey>,
    pub bump: u8,
}

impl PrizeRemovals {
    pub const MAX_PLAYERS: usize = 10;
}
