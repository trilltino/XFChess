//! Solana Actions ("Blinks") for tournaments. See `routes` for the endpoints.

pub mod anti_cheat;
pub mod core;
pub mod routes;

pub use core::{
    build_claim_prize_transaction, build_register_transaction, build_start_tournament_transactions,
    check_wallet_balance, join_card, validate_registration, Action, ActionLinks, ActionMetadata,
    BalanceResult, RegisterTransactionRequest, TransactionResponse, ValidationResult,
    ACTION_VERSION,
};

pub use routes::{blinks_admin_routes, blinks_routes};
