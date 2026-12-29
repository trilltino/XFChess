//! USDC held for games and tournaments.
//!
//! Every stake, entry fee and bond sits in the associated token account of the escrow PDA
//! it belongs to, so nobody but this program can move it. Token accounts are passed as
//! remaining accounts, in the order each function documents.
//!
//! A player may only be paid into a USDC account that player owns. The payer (our server)
//! creates it when it is missing, so closing or losing one can never block a payout.

use crate::constants::{USDC_DECIMALS, USDC_MINT, WAGER_ESCROW_SEED};
use crate::errors::GameErrorCode;
use crate::state::Game;
use anchor_lang::prelude::*;
use anchor_spl::associated_token::get_associated_token_address;
use anchor_spl::token::{self, CloseAccount, Token, TokenAccount, TransferChecked};

/// The standard USDC account of `owner`.
pub fn account_of(owner: &Pubkey) -> Pubkey {
    get_associated_token_address(owner, &USDC_MINT)
}

/// Whether the game's stakes are in USDC. `false`: a game from before USDC, held in SOL.
pub fn is_usdc_game(game: &Game) -> Result<bool> {
    match game.wager_token {
        None => Ok(false),
        Some(mint) if mint == USDC_MINT => Ok(true),
        Some(_) => err!(GameErrorCode::InvalidMint),
    }
}

fn require_programs(mint: &AccountInfo<'_>, token_program: &AccountInfo<'_>) -> Result<()> {
    require_keys_eq!(*mint.key, USDC_MINT, GameErrorCode::InvalidMint);
    require_keys_eq!(
        *token_program.key,
        Token::id(),
        GameErrorCode::MissingTokenAccounts
    );
    Ok(())
}

/// `None` when the account was never created or is already closed.
fn read(info: &AccountInfo<'_>) -> Result<Option<TokenAccount>> {
    if *info.owner == System::id() && info.data_is_empty() {
        return Ok(None);
    }
    require_keys_eq!(
        *info.owner,
        Token::id(),
        GameErrorCode::MissingTokenAccounts
    );
    Ok(Some(TokenAccount::try_deserialize(
        &mut &info.try_borrow_data()?[..],
    )?))
}

fn balance(info: &AccountInfo<'_>) -> Result<u64> {
    Ok(read(info)?.map_or(0, |account| account.amount))
}

/// The account must hold USDC and belong to `owner`.
fn require_owned_by(info: &AccountInfo<'_>, owner: &Pubkey) -> Result<()> {
    let account = read(info)?.ok_or(GameErrorCode::MissingTokenAccounts)?;
    require_keys_eq!(account.mint, USDC_MINT, GameErrorCode::InvalidMint);
    require_keys_eq!(account.owner, *owner, GameErrorCode::PayoutAccountMismatch);
    Ok(())
}

fn transfer<'info>(
    mint: &AccountInfo<'info>,
    from: &AccountInfo<'info>,
    to: &AccountInfo<'info>,
    authority: &AccountInfo<'info>,
    signer: &[&[&[u8]]],
    units: u64,
) -> Result<()> {
    if units == 0 {
        return Ok(());
    }
    token::transfer_checked(
        CpiContext::new_with_signer(
            Token::id(),
            TransferChecked {
                from: from.clone(),
                mint: mint.clone(),
                to: to.clone(),
                authority: authority.clone(),
            },
            signer,
        ),
        units,
        USDC_DECIMALS,
    )
}

/// Moves `units` from the payer into the USDC account of `escrow_owner`.
///
/// Accounts: mint, the payer's USDC account, the escrow's USDC account, token program.
pub fn pay_in<'info>(
    accounts: &[AccountInfo<'info>],
    escrow_owner: &Pubkey,
    authority: &AccountInfo<'info>,
    signer: &[&[&[u8]]],
    units: u64,
) -> Result<()> {
    let [mint, from, escrow, token_program, ..] = accounts else {
        return err!(GameErrorCode::MissingTokenAccounts);
    };
    require_programs(mint, token_program)?;
    require_keys_eq!(
        *escrow.key,
        account_of(escrow_owner),
        GameErrorCode::MissingTokenAccounts
    );
    transfer(mint, from, escrow, authority, signer, units)
}

/// Pays from the USDC account of a wallet that signed, into one that `owner` owns.
pub fn pay_from_wallet<'info>(
    mint: &AccountInfo<'info>,
    from: &AccountInfo<'info>,
    to: &AccountInfo<'info>,
    owner: &Pubkey,
    wallet: &AccountInfo<'info>,
    units: u64,
) -> Result<()> {
    require_keys_eq!(*mint.key, USDC_MINT, GameErrorCode::InvalidMint);
    require_owned_by(to, owner)?;
    transfer(mint, from, to, wallet, &[], units)
}

/// A USDC account owned by one of this program's PDAs, with what is needed to empty it.
pub struct Escrow<'a, 'info> {
    mint: &'a AccountInfo<'info>,
    account: &'a AccountInfo<'info>,
    authority: AccountInfo<'info>,
    seeds: &'a [&'a [u8]],
}

impl<'a, 'info> Escrow<'a, 'info> {
    pub fn new(
        mint: &'a AccountInfo<'info>,
        account: &'a AccountInfo<'info>,
        token_program: &AccountInfo<'info>,
        authority: AccountInfo<'info>,
        seeds: &'a [&'a [u8]],
    ) -> Result<Self> {
        require_programs(mint, token_program)?;
        require_keys_eq!(
            *account.key,
            account_of(authority.key),
            GameErrorCode::MissingTokenAccounts
        );
        Ok(Self {
            mint,
            account,
            authority,
            seeds,
        })
    }

    pub fn balance(&self) -> Result<u64> {
        balance(self.account)
    }

    /// Pays into a USDC account that `owner` owns.
    pub fn pay(&self, to: &AccountInfo<'info>, owner: &Pubkey, units: u64) -> Result<()> {
        if units == 0 {
            return Ok(());
        }
        require_owned_by(to, owner)?;
        transfer(
            self.mint,
            self.account,
            to,
            &self.authority,
            &[self.seeds],
            units,
        )
    }

    /// Sends whatever is left (someone may have sent USDC to the escrow) to `rest_to`, then
    /// closes the account and returns its deposit. Does nothing when it is already closed.
    pub fn close(
        &self,
        rest_to: &AccountInfo<'info>,
        rest_owner: &Pubkey,
        deposit_to: &AccountInfo<'info>,
    ) -> Result<()> {
        if read(self.account)?.is_none() {
            return Ok(());
        }
        self.pay(rest_to, rest_owner, self.balance()?)?;
        token::close_account(CpiContext::new_with_signer(
            Token::id(),
            CloseAccount {
                account: self.account.clone(),
                destination: deposit_to.clone(),
                authority: self.authority.clone(),
            },
            &[self.seeds],
        ))
    }
}

/// The signer seeds of a game's escrow PDA.
pub struct GameSeeds {
    game_id: [u8; 8],
    bump: [u8; 1],
}

impl GameSeeds {
    pub fn new(game_id: u64, bump: u8) -> Self {
        Self {
            game_id: game_id.to_le_bytes(),
            bump: [bump],
        }
    }

    pub fn as_seeds(&self) -> [&[u8]; 3] {
        [WAGER_ESCROW_SEED, &self.game_id, &self.bump]
    }
}

/// A game's USDC escrow and everyone it can pay.
///
/// Accounts: mint, token program, the escrow's USDC account, white's USDC account, black's
/// USDC account, the game's fee payer, and (only where the fee is paid) the treasury's
/// USDC account. An account that will not be paid may be any address.
pub struct GamePayout<'a, 'info> {
    pub escrow: Escrow<'a, 'info>,
    white: (&'a AccountInfo<'info>, Pubkey),
    black: (&'a AccountInfo<'info>, Pubkey),
    deposit_to: &'a AccountInfo<'info>,
    treasury: Option<&'a AccountInfo<'info>>,
}

impl<'a, 'info> GamePayout<'a, 'info> {
    pub fn new(
        accounts: &'a [AccountInfo<'info>],
        escrow_pda: AccountInfo<'info>,
        seeds: &'a [&'a [u8]],
        white: Pubkey,
        black: Pubkey,
    ) -> Result<Self> {
        let [mint, token_program, escrow, white_usdc, black_usdc, deposit_to, rest @ ..] = accounts
        else {
            return err!(GameErrorCode::MissingTokenAccounts);
        };
        Ok(Self {
            escrow: Escrow::new(mint, escrow, token_program, escrow_pda, seeds)?,
            white: (white_usdc, white),
            black: (black_usdc, black),
            deposit_to,
            treasury: rest.first(),
        })
    }

    pub fn pay_player(&self, player: Pubkey, units: u64) -> Result<()> {
        let (account, owner) = if player == self.white.1 {
            self.white
        } else {
            require_keys_eq!(player, self.black.1, GameErrorCode::NotInGame);
            self.black
        };
        self.escrow.pay(account, &owner, units)
    }

    pub fn pay_treasury(&self, vault: &Pubkey, units: u64) -> Result<()> {
        let account = self.treasury.ok_or(GameErrorCode::MissingTokenAccounts)?;
        self.escrow.pay(account, vault, units)
    }

    /// Returns each stake the escrow can still cover; a refund that was already made is
    /// not made twice. Says who was refunded.
    pub fn refund(&self, stake: u64, black_has_joined: bool) -> Result<(bool, bool)> {
        let white = stake > 0 && self.escrow.balance()? >= stake;
        if white {
            self.pay_player(self.white.1, stake)?;
        }
        let black = black_has_joined && stake > 0 && self.escrow.balance()? >= stake;
        if black {
            self.pay_player(self.black.1, stake)?;
        }
        Ok((white, black))
    }

    fn require_deposit_to(&self, fee_payer: &Pubkey) -> Result<()> {
        require_keys_eq!(
            *self.deposit_to.key,
            *fee_payer,
            GameErrorCode::FeePayerMismatch
        );
        Ok(())
    }

    /// Closes the escrow, giving anything left over to the game's creator.
    pub fn close_to_creator(&self, fee_payer: &Pubkey) -> Result<()> {
        self.require_deposit_to(fee_payer)?;
        self.escrow
            .close(self.white.0, &self.white.1, self.deposit_to)
    }

    /// Closes the escrow, giving anything left over to the treasury.
    pub fn close_to_treasury(&self, vault: &Pubkey, fee_payer: &Pubkey) -> Result<()> {
        self.require_deposit_to(fee_payer)?;
        let treasury = self.treasury.ok_or(GameErrorCode::MissingTokenAccounts)?;
        self.escrow.close(treasury, vault, self.deposit_to)
    }
}
