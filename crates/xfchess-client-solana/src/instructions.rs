use anyhow::Result;
use sha2::{Digest, Sha256};
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
};
use solana_system_interface::program as system_program;

pub const PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";

pub const GAME_SEED: &[u8] = b"game";
pub const MOVE_LOG_SEED: &[u8] = b"move_log";
pub const PROFILE_SEED: &[u8] = b"profile";
pub const USERNAME_SEED: &[u8] = b"username";
pub const WAGER_ESCROW_SEED: &[u8] = b"escrow";
pub const SESSION_DELEGATION_SEED: &[u8] = b"session_delegation";
pub const TOURNAMENT_SEED: &[u8] = b"tournament";
pub const TOURNAMENT_ESCROW_SEED: &[u8] = b"t_escrow";
pub const TOURNAMENT_MATCH_SEED: &[u8] = b"t_match";
pub const TOURNAMENT_PLAYERS_SEED: &[u8] = b"tourney_players";
pub const TOURNAMENT_USDC_PRIZE_SEED: &[u8] = b"t_usdc_prize";
pub const TREASURY_VAULT_SEED: &[u8] = b"treasury_vault";

pub fn required_shards(max_players: u16) -> u8 {
    match max_players {
        0..=64 => 1,
        65..=128 => 2,
        _ => 4,
    }
}

pub fn bracket_position(max_players: u16, match_index: u16) -> (u8, Option<u16>, u8) {
    let total_matches = max_players.saturating_sub(1);
    let mut round_start = 0u16;
    let mut round_size = max_players / 2;
    let mut round = 0u8;
    while round_size > 1 && match_index >= round_start + round_size {
        round_start += round_size;
        round_size /= 2;
        round += 1;
    }
    let pos_in_round = match_index - round_start;
    let next = if match_index + 1 >= total_matches {
        None // the final
    } else {
        Some(round_start + round_size + pos_in_round / 2)
    };
    (round, next, (pos_in_round % 2) as u8)
}

fn shard_meta(program_id: &Pubkey, tournament_id: u64, idx: u8, max_players: u16) -> AccountMeta {
    if idx < required_shards(max_players) {
        let pda = Pubkey::find_program_address(
            &[
                TOURNAMENT_PLAYERS_SEED,
                &[idx],
                &tournament_id.to_le_bytes(),
            ],
            program_id,
        )
        .0;
        AccountMeta::new(pda, false)
    } else {
        AccountMeta::new_readonly(*program_id, false)
    }
}

fn anchor_discriminator(fn_name: &str) -> [u8; 8] {
    let mut hasher = Sha256::new();
    hasher.update(format!("global:{}", fn_name).as_bytes());
    let hash = hasher.finalize();
    let mut disc = [0u8; 8];
    disc.copy_from_slice(&hash[..8]);
    disc
}

pub const TOKEN_PROGRAM: Pubkey =
    Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const ASSOCIATED_TOKEN_PROGRAM: Pubkey =
    Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
/// Circle's test USDC, which the devnet program takes stakes in.
pub const DEVNET_USDC_MINT: Pubkey =
    Pubkey::from_str_const("4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU");

/// The standard USDC account of `owner`.
pub fn usdc_account(owner: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[
            owner.as_ref(),
            TOKEN_PROGRAM.as_ref(),
            DEVNET_USDC_MINT.as_ref(),
        ],
        &ASSOCIATED_TOKEN_PROGRAM,
    )
    .0
}

/// Creates the standard USDC account of `owner`; does nothing when it already exists.
pub fn create_usdc_account_ix(payer: Pubkey, owner: Pubkey) -> Instruction {
    Instruction {
        program_id: ASSOCIATED_TOKEN_PROGRAM,
        accounts: vec![
            AccountMeta::new(payer, true),
            AccountMeta::new(usdc_account(&owner), false),
            AccountMeta::new_readonly(owner, false),
            AccountMeta::new_readonly(DEVNET_USDC_MINT, false),
            AccountMeta::new_readonly(system_program::id(), false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ],
        data: vec![1], // CreateIdempotent
    }
}

pub fn game_escrow(program_id: &Pubkey, game_id: u64) -> Pubkey {
    Pubkey::find_program_address(&[WAGER_ESCROW_SEED, &game_id.to_le_bytes()], program_id).0
}

pub fn tournament_escrow(program_id: &Pubkey, tournament_id: u64) -> Pubkey {
    Pubkey::find_program_address(
        &[TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        program_id,
    )
    .0
}

/// The accounts to move USDC from the standard account of `payer` into that of `escrow`,
/// which must already exist.
pub fn pay_in_metas(payer: &Pubkey, escrow: &Pubkey) -> Vec<AccountMeta> {
    vec![
        AccountMeta::new_readonly(DEVNET_USDC_MINT, false),
        AccountMeta::new(usdc_account(payer), false),
        AccountMeta::new(usdc_account(escrow), false),
        AccountMeta::new_readonly(TOKEN_PROGRAM, false),
    ]
}

/// The accounts to pay out a game staked in USDC. `deposit_to` gets the escrow account's
/// deposit back: the wallet that paid the game's network costs.
pub fn game_payout_metas(
    program_id: &Pubkey,
    game_id: u64,
    white: &Pubkey,
    black: &Pubkey,
    deposit_to: &Pubkey,
) -> Vec<AccountMeta> {
    let treasury_vault = Pubkey::find_program_address(&[TREASURY_VAULT_SEED], program_id).0;
    vec![
        AccountMeta::new_readonly(DEVNET_USDC_MINT, false),
        AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        AccountMeta::new(usdc_account(&game_escrow(program_id, game_id)), false),
        AccountMeta::new(usdc_account(white), false),
        AccountMeta::new(usdc_account(black), false),
        AccountMeta::new(*deposit_to, false),
        AccountMeta::new(usdc_account(&treasury_vault), false),
    ]
}

fn borsh_string(s: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(4 + s.len());
    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
    buf
}

#[allow(clippy::too_many_arguments)]
pub fn create_game_ix(
    program_id: Pubkey,
    player: Pubkey,
    fee_payer: Pubkey,
    game_id: u64,
    wager_amount: u64,
    match_type: u8,
    platform_fee: u64,
    base_time_seconds: u64,
    increment_seconds: u16,
) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let escrow_pda =
        Pubkey::find_program_address(&[WAGER_ESCROW_SEED, &game_id.to_le_bytes()], &program_id).0;

    let mut data = anchor_discriminator("create_game").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());
    data.extend_from_slice(&wager_amount.to_le_bytes());
    // MatchType Anchor enum: Free=0, Rated=1
    data.push(match_type);
    // platform_fee: u64 LE (ignored: the program sets the fee itself)
    data.extend_from_slice(&platform_fee.to_le_bytes());
    // base_time_seconds: u64 LE, increment_seconds: u16 LE
    data.extend_from_slice(&base_time_seconds.to_le_bytes());
    data.extend_from_slice(&increment_seconds.to_le_bytes());

    let mut accounts = vec![
        AccountMeta::new(game_pda, false),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new(player, true),
        AccountMeta::new(fee_payer, true),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &game_id.to_le_bytes()],
                &program_id,
            )
            .0,
            false,
        ),
    ];
    if wager_amount > 0 {
        accounts.push(AccountMeta::new_readonly(
            Pubkey::find_program_address(&[b"config"], &program_id).0,
            false,
        ));
        accounts.extend(pay_in_metas(&player, &escrow_pda));
    }

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

/// `staked`: whether the game has a stake, which joining pays.
pub fn join_game_ix(
    program_id: Pubkey,
    player: Pubkey,
    white_player: Pubkey,
    fee_payer: Pubkey,
    game_id: u64,
    staked: bool,
) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let player_profile_pda =
        Pubkey::find_program_address(&[PROFILE_SEED, player.as_ref()], &program_id).0;
    let escrow_pda =
        Pubkey::find_program_address(&[WAGER_ESCROW_SEED, &game_id.to_le_bytes()], &program_id).0;
    let white_profile_pda =
        Pubkey::find_program_address(&[PROFILE_SEED, white_player.as_ref()], &program_id).0;

    let mut data = anchor_discriminator("join_game").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());

    let mut accounts = vec![
        AccountMeta::new(game_pda, false),
        AccountMeta::new(player_profile_pda, false),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new_readonly(white_profile_pda, false),
        AccountMeta::new(player, true),
        AccountMeta::new(fee_payer, true),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &game_id.to_le_bytes()],
                &program_id,
            )
            .0,
            false,
        ),
    ];
    if staked {
        accounts.extend(pay_in_metas(&player, &escrow_pda));
    }

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

/// `usdc_deposit_to`: for a game staked in USDC, the wallet that paid its network costs.
pub fn cancel_game_ix(
    program_id: Pubkey,
    player: Pubkey,
    white: Pubkey,
    black: Pubkey,
    game_id: u64,
    usdc_deposit_to: Option<Pubkey>,
) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let escrow_pda =
        Pubkey::find_program_address(&[WAGER_ESCROW_SEED, &game_id.to_le_bytes()], &program_id).0;

    let mut data = anchor_discriminator("cancel_game").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());

    let mut accounts = vec![
        AccountMeta::new(game_pda, false),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new(player, true),
        AccountMeta::new(white, false),
        AccountMeta::new(black, false),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &game_id.to_le_bytes()],
                &program_id,
            )
            .0,
            false,
        ),
    ];
    if let Some(deposit_to) = usdc_deposit_to {
        accounts.extend(game_payout_metas(
            &program_id,
            game_id,
            &white,
            &black,
            &deposit_to,
        ));
    }

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

/// Reclaim a stake nobody joined after 24 hours. `usdc_deposit_to` as in [`cancel_game_ix`].
pub fn withdraw_expired_wager_ix(
    program_id: Pubkey,
    creator: Pubkey,
    game_id: u64,
    usdc_deposit_to: Option<Pubkey>,
) -> Instruction {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let escrow_pda =
        Pubkey::find_program_address(&[WAGER_ESCROW_SEED, &game_id.to_le_bytes()], &program_id).0;

    let mut data = anchor_discriminator("withdraw_expired_wager").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());

    let mut accounts = vec![
        AccountMeta::new(game_pda, false),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new(creator, true),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &game_id.to_le_bytes()],
                &program_id,
            )
            .0,
            false,
        ),
    ];
    if let Some(deposit_to) = usdc_deposit_to {
        accounts.extend(game_payout_metas(
            &program_id,
            game_id,
            &creator,
            &creator,
            &deposit_to,
        ));
    }

    Instruction {
        program_id,
        accounts,
        data,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn record_move_ix(
    program_id: Pubkey,
    session_key: Pubkey,
    wallet_player: Pubkey,
    game_id: u64,
    move_uci: [u8; 5],
    next_board: [u8; 68],
    nonce: u64,
    signature: Option<Vec<u8>>,
) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let session_pda = Pubkey::find_program_address(
        &[
            b"session_delegation",
            &game_id.to_le_bytes(),
            wallet_player.as_ref(),
        ],
        &program_id,
    )
    .0;

    let mut data = anchor_discriminator("record_move").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());
    data.extend_from_slice(&move_uci);
    data.extend_from_slice(&next_board);
    data.extend_from_slice(&nonce.to_le_bytes());

    if let Some(sig) = signature {
        data.push(1);
        data.extend_from_slice(&(sig.len() as u32).to_le_bytes());
        data.extend_from_slice(&sig);
    } else {
        data.push(0);
    }
    data.push(0);

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(game_pda, false),
            AccountMeta::new_readonly(session_key, true),
            AccountMeta::new(session_pda, false),
        ],
        data,
    })
}

/// `usdc_deposit_to` as in [`cancel_game_ix`].
pub fn finalize_game_ix(
    program_id: Pubkey,
    game_id: u64,
    white_pubkey: Pubkey,
    black_pubkey: Pubkey,
    fee_payer: Pubkey,
    usdc_deposit_to: Option<Pubkey>,
) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let white_profile =
        Pubkey::find_program_address(&[PROFILE_SEED, white_pubkey.as_ref()], &program_id).0;
    let black_profile =
        Pubkey::find_program_address(&[PROFILE_SEED, black_pubkey.as_ref()], &program_id).0;
    let escrow_pda =
        Pubkey::find_program_address(&[WAGER_ESCROW_SEED, &game_id.to_le_bytes()], &program_id).0;
    let treasury_vault = Pubkey::find_program_address(&[TREASURY_VAULT_SEED], &program_id).0;

    let mut data = anchor_discriminator("finalize_game").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());

    let mut accounts = vec![
        AccountMeta::new(game_pda, false),
        AccountMeta::new(white_profile, false),
        AccountMeta::new(black_profile, false),
        AccountMeta::new(white_pubkey, false),
        AccountMeta::new(black_pubkey, false),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new(treasury_vault, false),
        AccountMeta::new(fee_payer, true),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new_readonly(
            Pubkey::find_program_address(&[b"config"], &program_id).0,
            false,
        ),
        // No review key: Anchor reads the program's own address as "none". A wager
        // still inside its fair play wait is refused until the wait is over.
        AccountMeta::new_readonly(program_id, false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &game_id.to_le_bytes()],
                &program_id,
            )
            .0,
            false,
        ),
    ];
    if let Some(deposit_to) = usdc_deposit_to {
        accounts.extend(game_payout_metas(
            &program_id,
            game_id,
            &white_pubkey,
            &black_pubkey,
            &deposit_to,
        ));
    }

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

pub fn offer_draw_ix(program_id: Pubkey, game_id: u64, player: Pubkey) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;

    let mut data = anchor_discriminator("offer_draw").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(game_pda, false),
            AccountMeta::new_readonly(player, true),
        ],
        data,
    })
}

pub fn accept_draw_ix(program_id: Pubkey, game_id: u64, player: Pubkey) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;

    let mut data = anchor_discriminator("accept_draw").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(game_pda, false),
            AccountMeta::new_readonly(player, true),
        ],
        data,
    })
}

pub fn resign_ix(program_id: Pubkey, game_id: u64, player: Pubkey) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;

    let mut data = anchor_discriminator("resign").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(game_pda, false),
            AccountMeta::new_readonly(player, true),
        ],
        data,
    })
}

/// A FIDE draw claim (Articles 9.2/9.3). `repetition` selects
/// `claim_repetition_draw`, otherwise `claim_fifty_move_draw`. `expected_nonce`
/// is the game nonce the claimant adjudicated against; `claim_nonce` is the
/// next unused claim nonce. `intended_move` is the irrevocably declared legal
/// move for a prospective claim; it is never applied by a successful claim.
/// `session` is `Some((session_key, wallet_player))` when a per-game session
/// key signs for `wallet_player`; otherwise `claimant` is the player's wallet.
#[allow(clippy::too_many_arguments)]
pub fn claim_draw_ix(
    program_id: Pubkey,
    game_id: u64,
    claimant: Pubkey,
    session: Option<Pubkey>,
    expected_nonce: u64,
    claim_nonce: u64,
    intended_move: Option<[u8; 5]>,
    repetition: bool,
) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let name = if repetition {
        "claim_repetition_draw"
    } else {
        "claim_fifty_move_draw"
    };
    let mut data = anchor_discriminator(name).to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());
    data.extend_from_slice(&expected_nonce.to_le_bytes());
    data.extend_from_slice(&claim_nonce.to_le_bytes());
    match intended_move {
        Some(uci) => {
            data.push(1);
            data.extend_from_slice(&uci);
        }
        None => data.push(0),
    }
    // Anchor encodes an absent optional account as the program id.
    let session_account = match session {
        Some(wallet_player) => AccountMeta::new_readonly(
            Pubkey::find_program_address(
                &[
                    b"session_delegation",
                    &game_id.to_le_bytes(),
                    wallet_player.as_ref(),
                ],
                &program_id,
            )
            .0,
            false,
        ),
        None => AccountMeta::new_readonly(program_id, false),
    };
    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(game_pda, false),
            AccountMeta::new_readonly(claimant, true),
            session_account,
            AccountMeta::new_readonly(program_id, false),
        ],
        data,
    })
}

pub fn authorize_session_key_ix(
    program_id: Pubkey,
    player: Pubkey,
    game_id: u64,
    session_pubkey: Pubkey,
    duration_seconds: i64,
    fee_payer: Pubkey,
) -> Result<Instruction> {
    let game_pda =
        Pubkey::find_program_address(&[GAME_SEED, &game_id.to_le_bytes()], &program_id).0;
    let session_delegation_pda = Pubkey::find_program_address(
        &[
            SESSION_DELEGATION_SEED,
            &game_id.to_le_bytes(),
            player.as_ref(),
        ],
        &program_id,
    )
    .0;

    let mut data = anchor_discriminator("authorize_session_key").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());
    data.extend_from_slice(session_pubkey.as_ref());
    data.extend_from_slice(&duration_seconds.to_le_bytes());

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(game_pda, false),
            AccountMeta::new(session_delegation_pda, false),
            AccountMeta::new(player, true),
            AccountMeta::new(fee_payer, true),
            AccountMeta::new_readonly(system_program::id(), false),
        ],
        data,
    })
}

/// Disputes a finished game. For a game staked in USDC, `staked_in_usdc`, the bond joins
/// the stakes in the game's escrow.
pub fn dispute_game_ix(
    program_id: Pubkey,
    player: Pubkey,
    fee_payer: Pubkey,
    game_id: u64,
    reason: &str,
    evidence_hash: [u8; 32],
    staked_in_usdc: bool,
) -> Instruction {
    let pda =
        |seed: &[u8]| Pubkey::find_program_address(&[seed, &game_id.to_le_bytes()], &program_id).0;
    let mut data = anchor_discriminator("dispute_game").to_vec();
    data.extend_from_slice(&game_id.to_le_bytes());
    data.extend(borsh_string(reason));
    data.extend_from_slice(&evidence_hash);
    let mut accounts = vec![
        AccountMeta::new(pda(GAME_SEED), false),
        AccountMeta::new(pda(b"dispute"), false),
        AccountMeta::new(player, true),
        AccountMeta::new(fee_payer, true),
        AccountMeta::new_readonly(system_program::id(), false),
        AccountMeta::new_readonly(
            Pubkey::find_program_address(&[b"config"], &program_id).0,
            false,
        ),
    ];
    if staked_in_usdc {
        accounts.extend(pay_in_metas(&player, &pda(WAGER_ESCROW_SEED)));
    }
    Instruction {
        program_id,
        accounts,
        data,
    }
}

pub fn init_profile_ix(
    program_id: Pubkey,
    player: Pubkey,
    username: String,
    country: String,
    date_of_birth: i64,
) -> Result<Instruction> {
    let player_profile_pda =
        Pubkey::find_program_address(&[PROFILE_SEED, player.as_ref()], &program_id).0;

    let username_record_pda =
        Pubkey::find_program_address(&[USERNAME_SEED, username.as_bytes()], &program_id).0;

    let mut data = anchor_discriminator("init_profile").to_vec();
    data.extend(borsh_string(&username));
    data.extend(borsh_string(&country));
    data.extend(date_of_birth.to_le_bytes());

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(player_profile_pda, false),
            AccountMeta::new(username_record_pda, false),
            AccountMeta::new(player, true),
            AccountMeta::new_readonly(system_program::id(), false),
        ],
        data,
    })
}

pub fn verify_profile_ix(program_id: Pubkey, admin: Pubkey, player: Pubkey) -> Result<Instruction> {
    let player_profile_pda =
        Pubkey::find_program_address(&[PROFILE_SEED, player.as_ref()], &program_id).0;

    let data = anchor_discriminator("verify_profile").to_vec();

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(player_profile_pda, false),
            AccountMeta::new(admin, true), // The KYC authority fee-payer
            AccountMeta::new_readonly(player, false),
        ],
        data,
    })
}

pub fn set_username_ix(program_id: Pubkey, player: Pubkey, username: &str) -> Result<Instruction> {
    let player_profile_pda =
        Pubkey::find_program_address(&[PROFILE_SEED, player.as_ref()], &program_id).0;

    let username_record_pda =
        Pubkey::find_program_address(&[USERNAME_SEED, username.as_bytes()], &program_id).0;

    let mut data = anchor_discriminator("set_username").to_vec();
    data.extend(borsh_string(username));

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(player_profile_pda, false),
            AccountMeta::new(username_record_pda, false),
            AccountMeta::new(player, true),
            AccountMeta::new_readonly(player, false), // authority = player
            AccountMeta::new_readonly(system_program::id(), false),
        ],
        data,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn initialize_tournament_ix(
    program_id: Pubkey,
    authority: Pubkey,
    tournament_id: u64,
    name: &str,
    entry_fee: u64,
    max_players: u16,
    host_treasury: Pubkey,
    base_time_seconds: u64,
    increment_seconds: u16,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let usdc_prize_escrow_authority = Pubkey::find_program_address(
        &[TOURNAMENT_USDC_PRIZE_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;

    let prize_shares: [u16; 10] = if max_players <= 2 {
        [7000, 3000, 0, 0, 0, 0, 0, 0, 0, 0] // head-to-head: no 3rd place
    } else {
        [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0]
    };

    let mut data = anchor_discriminator("initialize_tournament").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend(borsh_string(name));
    data.extend_from_slice(&entry_fee.to_le_bytes());
    data.extend_from_slice(&max_players.to_le_bytes());
    data.push(1); // TournamentType::SingleElimination (borsh variant 1; Swiss { rounds } is 0)
    data.extend_from_slice(&0u32.to_le_bytes()); // elo_min
    data.extend_from_slice(&u32::MAX.to_le_bytes()); // elo_max
    data.extend_from_slice(&max_players.to_le_bytes()); // min_players
    for share in prize_shares {
        data.extend_from_slice(&share.to_le_bytes());
    }
    data.extend_from_slice(&0u64.to_le_bytes()); // platform_fee
    data.push(0); // winner_takes_all = false
    data.extend_from_slice(host_treasury.as_ref());
    data.push(0); // no sponsored prize; entry fees are always USDC
    data.extend_from_slice(&base_time_seconds.to_le_bytes());
    data.extend_from_slice(&increment_seconds.to_le_bytes());

    Ok(Instruction {
        program_id,
        // Account order must match `InitializeTournament`; the two optional
        // USDC accounts are passed as the program ID (Anchor's `None` marker).
        accounts: vec![
            AccountMeta::new(tournament_pda, false),
            AccountMeta::new_readonly(usdc_prize_escrow_authority, false),
            AccountMeta::new_readonly(program_id, false),
            AccountMeta::new_readonly(program_id, false),
            AccountMeta::new(authority, true),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
            AccountMeta::new_readonly(ASSOCIATED_TOKEN_PROGRAM, false),
            AccountMeta::new_readonly(system_program::id(), false),
        ],
        data,
    })
}

pub fn initialize_escrow_ix(
    program_id: Pubkey,
    authority: Pubkey,
    tournament_id: u64,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let escrow_pda = Pubkey::find_program_address(
        &[TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;

    let mut data = anchor_discriminator("initialize_tournament_escrow").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new_readonly(tournament_pda, false),
            AccountMeta::new(escrow_pda, false),
            AccountMeta::new(authority, true),
            AccountMeta::new_readonly(system_program::id(), false),
        ],
        data,
    })
}

pub fn initialize_shards_ix(
    program_id: Pubkey,
    authority: Pubkey,
    tournament_id: u64,
    max_players: u16,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let shard = |idx: u8| {
        Pubkey::find_program_address(
            &[
                TOURNAMENT_PLAYERS_SEED,
                &[idx],
                &tournament_id.to_le_bytes(),
            ],
            &program_id,
        )
        .0
    };

    let (name, shard_count) = if max_players <= 64 {
        ("initialize_shards_small", 1u8)
    } else if max_players <= 128 {
        ("initialize_shards_medium", 2)
    } else {
        ("initialize_shards_large", 4)
    };

    let mut data = anchor_discriminator(name).to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());

    let mut accounts = vec![AccountMeta::new_readonly(tournament_pda, false)];
    for idx in 0..shard_count {
        accounts.push(AccountMeta::new(shard(idx), false));
    }
    accounts.push(AccountMeta::new(authority, true));
    accounts.push(AccountMeta::new_readonly(system_program::id(), false));

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

pub fn register_player_ix(
    program_id: Pubkey,
    player: Pubkey,
    tournament_id: u64,
    max_players: u16,
    host_treasury: Pubkey,
    elo: u32,
    entry_fee: u64,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let escrow_pda = Pubkey::find_program_address(
        &[TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let player_profile_pda =
        Pubkey::find_program_address(&[PROFILE_SEED, player.as_ref()], &program_id).0;

    let mut data = anchor_discriminator("register_player").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend_from_slice(&elo.to_le_bytes());

    // Account order must match `RegisterPlayer`: tournament, profile,
    // player, escrow, shards 0-3, host_treasury, system_program.
    let mut accounts = vec![
        AccountMeta::new(tournament_pda, false),
        AccountMeta::new_readonly(player_profile_pda, false),
        AccountMeta::new(player, true),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new(
            Pubkey::find_program_address(
                &[
                    TOURNAMENT_PLAYERS_SEED,
                    &[0u8],
                    &tournament_id.to_le_bytes(),
                ],
                &program_id,
            )
            .0,
            false,
        ),
        shard_meta(&program_id, tournament_id, 1, max_players),
        shard_meta(&program_id, tournament_id, 2, max_players),
        shard_meta(&program_id, tournament_id, 3, max_players),
        AccountMeta::new(host_treasury, false),
        AccountMeta::new_readonly(system_program::id(), false),
        // Pass accounts. The binding PDA is always required (empty and system-owned for a
        // tournament without a pass); the three optional ones are passed as `None`.
        AccountMeta::new_readonly(
            Pubkey::find_program_address(&[b"t_pass", &tournament_id.to_le_bytes()], &program_id).0,
            false,
        ),
        AccountMeta::new_readonly(program_id, false),
        AccountMeta::new_readonly(program_id, false),
        AccountMeta::new_readonly(program_id, false),
    ];
    if entry_fee > 0 {
        accounts.extend(pay_in_metas(&player, &escrow_pda));
    }

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

pub fn start_tournament_ix(
    program_id: Pubkey,
    authority: Pubkey,
    tournament_id: u64,
    max_players: u16,
    host_treasury: Pubkey,
    entry_fee: u64,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let escrow_pda = Pubkey::find_program_address(
        &[TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let shard_0 = Pubkey::find_program_address(
        &[
            TOURNAMENT_PLAYERS_SEED,
            &[0u8],
            &tournament_id.to_le_bytes(),
        ],
        &program_id,
    )
    .0;

    let mut data = anchor_discriminator("start_tournament").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());

    // Account order must match `StartTournament`: tournament, shards 0-3,
    // escrow, host_treasury, authority, system_program.
    let mut accounts = vec![
        AccountMeta::new(tournament_pda, false),
        AccountMeta::new(shard_0, false),
        shard_meta(&program_id, tournament_id, 1, max_players),
        shard_meta(&program_id, tournament_id, 2, max_players),
        shard_meta(&program_id, tournament_id, 3, max_players),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new(host_treasury, false),
        AccountMeta::new(authority, true),
        AccountMeta::new_readonly(system_program::id(), false),
    ];
    if entry_fee > 0 {
        accounts.extend([
            AccountMeta::new_readonly(DEVNET_USDC_MINT, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
            AccountMeta::new(usdc_account(&escrow_pda), false),
            AccountMeta::new(usdc_account(&host_treasury), false),
        ]);
    }

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn initialize_match_ix(
    program_id: Pubkey,
    authority: Pubkey,
    tournament_id: u64,
    match_index: u16,
    round: u8,
    player_white: Option<Pubkey>,
    player_black: Option<Pubkey>,
    next_match_for_winner: Option<u16>,
    next_match_slot: u8,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let match_pda = Pubkey::find_program_address(
        &[
            TOURNAMENT_MATCH_SEED,
            &tournament_id.to_le_bytes(),
            &match_index.to_le_bytes(),
        ],
        &program_id,
    )
    .0;

    let mut data = anchor_discriminator("initialize_match").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend_from_slice(&match_index.to_le_bytes());
    data.push(round);
    for player in [player_white, player_black] {
        match player {
            Some(pk) => {
                data.push(1);
                data.extend_from_slice(pk.as_ref());
            }
            None => data.push(0),
        }
    }
    match next_match_for_winner {
        Some(n) => {
            data.push(1);
            data.extend_from_slice(&n.to_le_bytes());
        }
        None => data.push(0),
    }
    data.push(next_match_slot);

    Ok(Instruction {
        program_id,
        accounts: vec![
            AccountMeta::new(tournament_pda, false),
            AccountMeta::new(match_pda, false),
            AccountMeta::new(authority, true),
            AccountMeta::new_readonly(system_program::id(), false),
        ],
        data,
    })
}

pub fn record_match_result_ix(
    program_id: Pubkey,
    authority: Pubkey,
    tournament_id: u64,
    match_index: u16,
    winner: Pubkey,
    loser: Pubkey,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let match_pda = Pubkey::find_program_address(
        &[
            TOURNAMENT_MATCH_SEED,
            &tournament_id.to_le_bytes(),
            &match_index.to_le_bytes(),
        ],
        &program_id,
    )
    .0;

    let mut data = anchor_discriminator("record_match_result").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend_from_slice(&match_index.to_le_bytes());
    data.extend_from_slice(winner.as_ref());
    data.extend_from_slice(loser.as_ref());

    Ok(Instruction {
        program_id,
        // Account order must match `RecordMatchResult`: tournament, match, authority.
        accounts: vec![
            AccountMeta::new(tournament_pda, false),
            AccountMeta::new(match_pda, false),
            AccountMeta::new(authority, true),
        ],
        data,
    })
}

pub fn advance_winner_ix(
    program_id: Pubkey,
    authority: Pubkey,
    tournament_id: u64,
    source_match_index: u16,
    target_match_index: u16,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let match_pda = |idx: u16| {
        Pubkey::find_program_address(
            &[
                TOURNAMENT_MATCH_SEED,
                &tournament_id.to_le_bytes(),
                &idx.to_le_bytes(),
            ],
            &program_id,
        )
        .0
    };

    let mut data = anchor_discriminator("advance_winner").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend_from_slice(&source_match_index.to_le_bytes());
    data.extend_from_slice(&target_match_index.to_le_bytes());

    Ok(Instruction {
        program_id,
        // Account order must match `AdvanceWinner`: tournament, source, target, authority.
        accounts: vec![
            AccountMeta::new(tournament_pda, false),
            AccountMeta::new_readonly(match_pda(source_match_index), false),
            AccountMeta::new(match_pda(target_match_index), false),
            AccountMeta::new(authority, true),
        ],
        data,
    })
}

pub fn leave_tournament_ix(
    program_id: Pubkey,
    player: Pubkey,
    tournament_id: u64,
    max_players: u16,
    entry_fee: u64,
) -> Result<Instruction> {
    let tournament_pda = Pubkey::find_program_address(
        &[TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let escrow_pda = Pubkey::find_program_address(
        &[TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        &program_id,
    )
    .0;
    let shard_0 = Pubkey::find_program_address(
        &[
            TOURNAMENT_PLAYERS_SEED,
            &[0u8],
            &tournament_id.to_le_bytes(),
        ],
        &program_id,
    )
    .0;

    let mut data = anchor_discriminator("leave_tournament").to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());

    // Account order must match `LeaveTournament`: tournament, shards 0-3,
    // player, escrow, system_program.
    let mut accounts = vec![
        AccountMeta::new(tournament_pda, false),
        AccountMeta::new(shard_0, false),
        shard_meta(&program_id, tournament_id, 1, max_players),
        shard_meta(&program_id, tournament_id, 2, max_players),
        shard_meta(&program_id, tournament_id, 3, max_players),
        AccountMeta::new(player, true),
        AccountMeta::new(escrow_pda, false),
        AccountMeta::new_readonly(system_program::id(), false),
    ];
    if entry_fee > 0 {
        accounts.extend([
            AccountMeta::new_readonly(DEVNET_USDC_MINT, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
            AccountMeta::new(usdc_account(&escrow_pda), false),
            AccountMeta::new(usdc_account(&player), false),
        ]);
    }

    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

pub fn get_program_id() -> Result<Pubkey> {
    PROGRAM_ID
        .parse()
        .map_err(|e| anyhow::anyhow!("Invalid program ID: {}", e))
}

#[cfg(test)]
mod withdraw_expired_layout_tests {
    use super::*;
    use anchor_lang::{InstructionData, ToAccountMetas};

    #[test]
    fn withdraw_expired_wager_matches_the_program_encoding_and_account_order(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let program_id: Pubkey = PROGRAM_ID.parse()?;
        let creator = Pubkey::new_unique();
        let ix = withdraw_expired_wager_ix(program_id, creator, 77, None);
        assert_eq!(
            ix.data,
            xfchess_game::instruction::WithdrawExpiredWager { game_id: 77 }.data()
        );
        let mut expected = xfchess_game::accounts::WithdrawExpiredWager {
            game: ix.accounts[0].pubkey,
            escrow_pda: ix.accounts[1].pubkey,
            player: creator,
            system_program: system_program::id(),
        }
        .to_account_metas(None);
        expected.push(AccountMeta::new(
            Pubkey::find_program_address(
                &[b"recovery_identity", &77u64.to_le_bytes()],
                &program_id,
            )
            .0,
            false,
        ));
        let keys = |m: &[AccountMeta]| {
            m.iter()
                .map(|a| (a.pubkey, a.is_signer))
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&ix.accounts), keys(&expected));

        Ok(())
    }
}

#[cfg(test)]
mod game_action_layout_tests {
    use super::*;
    use anchor_lang::{InstructionData, ToAccountMetas};

    fn keys(metas: &[AccountMeta]) -> Vec<(Pubkey, bool, bool)> {
        metas
            .iter()
            .map(|a| (a.pubkey, a.is_signer, a.is_writable))
            .collect()
    }

    #[test]
    fn resign_matches_the_program_encoding_and_account_order(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let program_id: Pubkey = PROGRAM_ID.parse()?;
        let player = Pubkey::new_unique();
        let ix = resign_ix(program_id, player_game(), player)?;
        assert_eq!(
            ix.data,
            xfchess_game::instruction::Resign {
                game_id: player_game()
            }
            .data()
        );
        let expected = xfchess_game::accounts::ResignGame {
            game: ix.accounts[0].pubkey,
            player,
        }
        .to_account_metas(None);
        assert_eq!(keys(&ix.accounts), keys(&expected));
        Ok(())
    }

    #[test]
    fn draw_offer_and_acceptance_match_the_program_encoding(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let program_id: Pubkey = PROGRAM_ID.parse()?;
        let player = Pubkey::new_unique();
        let offer = offer_draw_ix(program_id, player_game(), player)?;
        assert_eq!(
            offer.data,
            xfchess_game::instruction::OfferDraw {
                game_id: player_game()
            }
            .data()
        );
        let accept = accept_draw_ix(program_id, player_game(), player)?;
        assert_eq!(
            accept.data,
            xfchess_game::instruction::AcceptDraw {
                game_id: player_game()
            }
            .data()
        );
        let expected = xfchess_game::accounts::OfferDraw {
            game: offer.accounts[0].pubkey,
            player,
        }
        .to_account_metas(None);
        assert_eq!(keys(&offer.accounts), keys(&expected));
        assert_eq!(keys(&accept.accounts), keys(&expected));
        Ok(())
    }

    fn player_game() -> u64 {
        4242
    }
}
