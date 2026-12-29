pub mod debug;
pub mod game_account;
pub mod game_discovery;
pub mod game_participants;
pub mod instructions;
pub mod routing;
pub mod rpc;
pub mod telemetry;
pub mod tournament_account;
pub mod transaction_fetch;
pub mod transactions;
pub mod usdc_accounts;
pub mod usdc_prize;
pub use usdc_accounts::recover_stuck_delegation;

pub use debug::{debug_transaction, format_debug_info, parse_program_error, TransactionDebugInfo};
pub use instructions::{
    advance_round_ix, advance_winner_ix, bracket_position, cancel_time_check_ix,
    cancel_tournament_ix, claim_prize_ix, claim_stale_dispute_ix, claim_timeout_ix,
    complete_swiss_tournament_ix, config_pda, create_tournament_game_ix, delegate_game_ix,
    dispute_pda, distribute_tournament_prizes_ix, finalize_game_ix,
    force_undelegate_after_timeout_ix, global_record_move_ix, hold_game_ix, initialize_escrow_ix,
    initialize_match_ix, initialize_shards_ix, initialize_tournament_ix, leave_tournament_ix,
    link_external_elo_ix, prize_removals_pda, record_move_ix, record_result_ix,
    record_swiss_result_ix, recover_stuck_delegation_ix, register_player_ix, remove_from_prizes_ix,
    request_force_undelegate_ix, required_shards, resolve_dispute_ix, schedule_time_check_ix,
    start_tournament_ix, undelegate_game_ix, update_fair_play_settings_ix, update_wager_prices_ix,
    verify_profile_ix, withdraw_treasury_ix, withdraw_treasury_usdc_ix, MatchInit, MoveInput,
    TournamentInit,
};
pub use routing::{rpc_for, rpc_url_for, Instr as RoutedInstr, Layer as RpcLayer};
pub use rpc::{
    fallback_rpc_url, make_rpc, read_with_failover, redact_url, redact_urls_in, rpc_url_or_devnet,
    wallet_signable_blockhash,
};
pub use telemetry::{classify_error_str, TxErrorCategory};
pub use transaction_fetch::{
    fetch_transaction_v1_aware, transaction_fetch_config, v1_read_required,
    FetchedSolanaTransaction, TransactionBuildPolicy, MAX_SUPPORTED_TX_VERSION,
};
pub use transactions::{
    cosign_and_submit_tx, empty_account, fund_account, sign_and_submit, sign_and_submit_async,
    sign_and_submit_er, sign_and_submit_tracked, sign_and_submit_tracked_with, signature_landed,
    submit_signed_tx,
};

pub const GAME_SEED: &[u8] = b"game";
pub const MOVE_LOG_SEED: &[u8] = b"move_log";
pub const SESSION_DELEGATION_SEED: &[u8] = b"session_delegation";
pub const PROFILE_SEED: &[u8] = b"profile";
pub const WAGER_ESCROW_SEED: &[u8] = b"escrow";
pub const TOURNAMENT_SEED: &[u8] = b"tournament";
pub const TOURNAMENT_ESCROW_SEED: &[u8] = b"t_escrow";
pub const TREASURY_VAULT_SEED: &[u8] = b"treasury_vault";

pub const MAGIC_CONTEXT_PUBKEY: &str = "MagicContext1111111111111111111111111111111";
pub const MAGIC_PROGRAM_PUBKEY: &str = "Magic11111111111111111111111111111111111111";
pub const DELEGATION_PROGRAM_ID: &str = "DELeGGvXpWV2fqJUhqcF5ZSYMS4JTLjteaAMARRSaeSh";
