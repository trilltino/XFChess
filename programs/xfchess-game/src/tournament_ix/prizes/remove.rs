use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use crate::tournament_ix::prizes::ledger::MAX_PRIZE_PLACES;
use anchor_lang::prelude::*;

/// Removes a player from an event's prizes for fair play reasons, before the event is
/// finished. The review key signs it after a person decided the case. When the event is
/// finished the places close up over removed players, so their prizes go to the next
/// players and never to us.
#[derive(Accounts)]
#[instruction(tournament_id: u64)]
pub struct RemoveFromPrizes<'info> {
    #[account(
        seeds = [TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        bump = tournament.bump
    )]
    pub tournament: Account<'info, Tournament>,
    #[account(
        init_if_needed,
        payer = review_authority,
        space = 8 + PrizeRemovals::INIT_SPACE,
        seeds = [PRIZE_REMOVALS_SEED, &tournament_id.to_le_bytes()],
        bump
    )]
    pub prize_removals: Account<'info, PrizeRemovals>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, ProgramConfig>,
    #[account(
        mut,
        constraint = config.review_key() == Some(review_authority.key())
            @ GameErrorCode::NotReviewAuthority
    )]
    pub review_authority: Signer<'info>,
    pub system_program: Program<'info, System>,
}

pub fn handler(ctx: Context<RemoveFromPrizes>, tournament_id: u64, player: Pubkey) -> Result<()> {
    let tournament = &ctx.accounts.tournament;
    require!(
        tournament.tournament_id == tournament_id,
        GameErrorCode::UnauthorizedAccess
    );
    require!(
        matches!(
            tournament.status,
            TournamentStatus::Registration | TournamentStatus::Active
        ),
        GameErrorCode::PrizeRemovalClosed
    );

    let removals = &mut ctx.accounts.prize_removals;
    removals.tournament_id = tournament_id;
    removals.bump = ctx.bumps.prize_removals;
    if removals.players.contains(&player) {
        return Ok(());
    }
    require!(
        removals.players.len() < PrizeRemovals::MAX_PLAYERS,
        GameErrorCode::TooManyPrizeRemovals
    );
    removals.players.push(player);
    Ok(())
}

/// The players removed from an event's prizes. The account must be the event's removal
/// record; when nobody was removed it does not exist yet, which means nobody.
pub fn removed_players(info: &AccountInfo<'_>, tournament_id: u64) -> Result<Vec<Pubkey>> {
    let expected = Pubkey::find_program_address(
        &[PRIZE_REMOVALS_SEED, &tournament_id.to_le_bytes()],
        &crate::ID,
    )
    .0;
    require_keys_eq!(*info.key, expected, GameErrorCode::InvalidRemainingAccounts);
    if info.owner == &System::id() && info.data_is_empty() {
        return Ok(Vec::new());
    }
    require!(
        info.owner == &crate::ID,
        GameErrorCode::InvalidRemainingAccounts
    );
    let record = PrizeRemovals::try_deserialize(&mut &info.try_borrow_data()?[..])?;
    require!(
        record.tournament_id == tournament_id,
        GameErrorCode::InvalidRemainingAccounts
    );
    Ok(record.players)
}

/// After removals left `filled` of the places that would have been `would_fill`, the
/// shares of the empty places go to the filled ones in proportion to their own shares,
/// so the whole prize is still paid to players. Nothing changes without a removal.
pub fn pass_on_empty_shares(
    shares: &mut [u16; MAX_PRIZE_PLACES],
    filled: usize,
    would_fill: usize,
) {
    let filled = filled.min(MAX_PRIZE_PLACES);
    let would_fill = would_fill.min(MAX_PRIZE_PLACES);
    if filled == 0 || filled >= would_fill {
        return;
    }
    let freed: u32 = shares[filled..would_fill]
        .iter()
        .map(|s| u32::from(*s))
        .sum();
    if freed == 0 {
        return;
    }
    for share in &mut shares[filled..would_fill] {
        *share = 0;
    }
    let kept: u32 = shares[..filled].iter().map(|s| u32::from(*s)).sum();
    let mut given = 0u32;
    for share in &mut shares[..filled] {
        let Some(extra) = (freed * u32::from(*share)).checked_div(kept) else {
            break;
        };
        given += extra;
        *share = share.saturating_add(u16::try_from(extra).unwrap_or(u16::MAX));
    }
    // The rounding remainder, or everything when no filled place had a share, goes to first.
    let rest = u16::try_from(freed - given).unwrap_or(u16::MAX);
    shares[0] = shares[0].saturating_add(rest);
}

/// Closes up the places over removed players: everyone below a removed player moves up.
/// Returns how many places are filled before and after.
pub fn close_up_places(
    places: &mut [Option<Pubkey>; MAX_PRIZE_PLACES],
    removed: &[Pubkey],
) -> (usize, usize) {
    let would_fill = places.iter().filter(|p| p.is_some()).count();
    let kept: Vec<Pubkey> = places
        .iter()
        .flatten()
        .filter(|p| !removed.contains(p))
        .copied()
        .collect();
    for (i, place) in places.iter_mut().enumerate() {
        *place = kept.get(i).copied();
    }
    (would_fill, kept.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_shares_go_to_the_filled_places() {
        let mut shares = [5000, 3000, 2000, 0, 0, 0, 0, 0, 0, 0];
        pass_on_empty_shares(&mut shares, 2, 3);
        assert_eq!(shares[2], 0);
        assert_eq!(shares.iter().map(|s| u32::from(*s)).sum::<u32>(), 10_000);
        assert_eq!(shares[0], 5000 + 1250);
        assert_eq!(shares[1], 3000 + 750);
    }

    #[test]
    fn nothing_changes_without_a_removal() {
        let mut shares = [6000, 4000, 0, 0, 0, 0, 0, 0, 0, 0];
        pass_on_empty_shares(&mut shares, 2, 2);
        assert_eq!(shares, [6000, 4000, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn places_close_up_over_removed_players() {
        let [a, b, c, d] = [0; 4].map(|_| Pubkey::new_unique());
        let mut places = [None; MAX_PRIZE_PLACES];
        places[..4].copy_from_slice(&[Some(a), Some(b), Some(c), Some(d)]);
        let (before, after) = close_up_places(&mut places, &[a]);
        assert_eq!((before, after), (4, 3));
        assert_eq!(&places[..4], &[Some(b), Some(c), Some(d), None]);
    }
}
