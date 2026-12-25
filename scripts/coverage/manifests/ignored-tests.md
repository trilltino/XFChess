# Ignored-test audit

28 ignored tests. Owners below are component ownership roles; no individual assignment is implied. Fixtures must never be run by a blanket `--ignored` job. Live runs need explicit secrets and funding.

| Test | Reason / prerequisites | Owner | Disposition |
|---|---|---|---|
| `apps/xfchess-client/tests/live_devnet_lifecycle.rs::creator_cancels_unjoined_wagered_game_and_is_refunded` | live devnet: spends ~0.01 SOL; set XFCHESS_LIVE_FUNDER and pass --ignored | client maintainers | nightly-live |
| `crates/anti-cheat/xfchess-anticheat/src/engine/stockfish.rs::fake_engine_child` | child process fixture | client maintainers | subprocess-fixture |
| `crates/chess/nimzovich_engine/src/perft.rs::kiwipete_depth4` | slow — run with `cargo test -- --ignored` | client maintainers | nightly-offline |
| `crates/chess/nimzovich_engine/src/perft.rs::pos3_depth4` | slow — run with `cargo test -- --ignored` | client maintainers | nightly-offline |
| `crates/chess/nimzovich_engine/src/perft.rs::start_depth5` | slow — run with `cargo test -- --ignored` | client maintainers | nightly-offline |
| `crates/chess/nimzovich_engine/src/search/mod.rs::bench_search_nodes_per_sec` | manual benchmark — run with --ignored --nocapture, ideally --release | client maintainers | manual-unbounded |
| `crates/chess/nimzovich_engine/tests/differential_perft.rs::locate_divergences` | diagnostic — run with --ignored --nocapture to locate movegen divergences | client maintainers | manual-unbounded |
| `crates/chess/nimzovich_engine/tests/perft_suite.rs::perft_known_counts_deep` | slow: run with --ignored or in nightly CI | client maintainers | nightly-offline |
| `crates/chess/xfchess-stockfish/src/tests.rs::bundled_engine` | requires bundled native Stockfish; cargo test -p xfchess-stockfish bundled_engine -- --ignored | client maintainers | nightly-offline |
| `crates/chess/xfchess-stockfish/src/tests.rs::fake_engine_child` | subprocess fixture, invoked only by protocol tests | client maintainers | subprocess-fixture |
| `crates/network/braid-http/src/client/fuzzer.rs::test_parser_fuzz_forever` | unbounded manual fuzz loop; owner: netcode maintainers; use bounded nightly fuzzing | netcode maintainers | manual-unbounded |
| `crates/network/braid-http/tests/reliable_channel.rs::child_journal_writer` | Only invoked by the process-crash regression | netcode maintainers | subprocess-fixture |
| `crates/network/braid-http/tests/xfchess_javascript.rs::javascript_and_rust_exchange_snapshots_and_range_patches` | Requires Node.js and BRAID_JS_SOURCE pointing to an upstream braid-http checkout | netcode maintainers | manual-upstream |
| `programs/xfchess-game/tests/local_er_integration_tests.rs::delegate_move_undelegate_restores_exact_game_bytes_and_retains_identity` | requires the explicitly started local L1/ER stack on ports 18899/17799 | contract maintainers | manual-local-stack |
| `programs/xfchess-game/tests/tournament_cancel_tests.rs::active_cancel_refunds_host_and_cannot_repeat` | Anchor 1.1.2 SOL transfer CPI is unsupported by the native host processor | contract maintainers | quarantine (review 2026-11-02) |
| `programs/xfchess-game/tests/tournament_pass_devnet.rs::the_deployed_programs_attest_expire_revoke_and_burn_passes` | spends Devnet SOL; needs VPS_KEYPAIR and PAYER_KEYPAIR | contract maintainers | nightly-live |
| `programs/xfchess-game/tests/tournament_registration_e2e_tests.rs::register_player_deposits_entry_fee_and_adds_to_shard` | needs vps_authority.json in the keys folder (XFCHESS_KEYS_DIR, default ~/.xfchess/keys); devnet-only | contract maintainers | nightly-live |
| `services/backend/src/signing/routes/game_log/stream.rs::the_reference_javascript_client_follows_a_game` | Requires Node.js and BRAID_JS_SOURCE pointing to an upstream braid-http checkout | netcode maintainers | manual-upstream |
| `services/backend/tests/e2e_rpc_live.rs::admin_creates_tournament_and_game_client_can_see_it` | hits a live RPC endpoint and spends real devnet SOL (3 on-chain inits) — opt in with --ignored | backend maintainers | nightly-live |
| `services/backend/tests/e2e_rpc_live.rs::debug_transaction_reports_real_on_chain_failure` | hits a live RPC endpoint (Triton in prod/staging) — opt in with --ignored | backend maintainers | nightly-live |
| `services/backend/tests/e2e_rpc_live.rs::debug_transaction_reports_real_on_chain_outcome` | hits a live RPC endpoint (Triton in prod/staging) — opt in with --ignored | backend maintainers | nightly-live |
| `services/backend/tests/e2e_rpc_live.rs::deployed_program_account_is_reachable_via_failover` | hits a live RPC endpoint (Triton in prod/staging) — opt in with --ignored | backend maintainers | nightly-live |
| `services/backend/tests/e2e_rpc_live.rs::fallback_url_is_independently_reachable` | hits a live RPC endpoint (Triton in prod/staging) — opt in with --ignored | backend maintainers | nightly-live |
| `services/backend/tests/e2e_rpc_live.rs::init_profile_flow_flips_onchain_username_set` | hits a live RPC endpoint and spends real devnet SOL (airdrop) — opt in with --ignored | backend maintainers | nightly-live |
| `services/backend/tests/e2e_rpc_live.rs::primary_rpc_reports_healthy` | hits a live RPC endpoint (Triton in prod/staging) — opt in with --ignored | backend maintainers | nightly-live |
| `services/backend/tests/fair_play_live.rs::wager_fair_play_rules_hold_on_devnet` | live devnet: needs ~0.2 SOL and the review and settings keys; pass --ignored | backend maintainers | nightly-live |
| `services/backend/tests/tournament_live.rs::bracket_swiss_and_cancelled_tournaments_run_to_the_payout` | live devnet: needs ~1 SOL and the tournament authority key; see the module doc | backend maintainers | nightly-live |
| `services/backend/tests/wagered_settlement_live.rs::wallet_signed_resign_and_agreed_draw_pay_out_after_the_rollup` | live devnet: needs ~0.15 SOL; set XFCHESS_LIVE_FUNDER and XFCHESS_LIVE_REVIEW and pass --ignored | backend maintainers | nightly-live |
