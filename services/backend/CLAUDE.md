# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

The XFChess backend is an Axum HTTP server between the game client and Solana. It builds wallet-approved transactions, signs delegated session and maintenance transactions, manages tournaments, relays P2P connections, and exposes metrics. Player wallet secrets stay on the client; service and session keys are sensitive backend credentials.

## Binaries

| Binary | Entry point | Purpose |
|--------|-------------|---------|
| `signing-server` | `src/signing_server.rs` → `backend::server::run` | The API server (local-dev name) |
| `signing-server-http` | `src/signing_server_http.rs` → `backend::server::run` | Same server — infra/ops/prod name (systemd, CI) |
| `backend` | `src/main.rs` | Stub — prints "use signing-server instead" |
| `vps_admin` | `src/bin/vps_admin.rs` | VPS admin tasks |
| `tournament_admin` | `src/bin/tournament_admin.rs` | CLI tournament management |
| `import_puzzles` | `src/bin/import_puzzles.rs` | Puzzle DB importer |
| `admin_password` | `src/bin/admin_password.rs` | Makes an `ADMIN_USERS` line (`just admin-password <name>`) |
| `treasury_signer` | `src/bin/treasury_signer.rs` | Signs and submits `withdraw_treasury` |
| `fair_play_settings` | `src/bin/fair_play_settings.rs` | Shows or sets the program's review key and wager wait (`CONFIG_AUTHORITY_KEY`) |
| `er_probe` | `src/bin/er_probe.rs` | Ephemeral Rollup connectivity probe |
| `convert_keys` | `src/bin/convert_keys.rs` | Prints keypairs in other formats; prints private keys, so run it only on a trusted terminal |

```bash
cargo run --bin signing-server
cargo test
cargo test test_name   # single test
```

## Module map

```
src/
├── signing/
│   ├── routes/          # HTTP handlers (auth, games, matchmaking, tournaments, puzzles, admin, RPC proxy)
│   ├── solana/          # Transaction building + RPC interaction
│   │   ├── telemetry.rs # Prometheus metric collection
│   │   └── debug.rs     # Transaction inspection API
│   ├── social/          # Friends, presence, lobby invites
│   ├── orchestrator.rs  # Settled tournament games → the format's rules, then on-chain reconcile
│   ├── elimination/     # Single-elimination bracket: draw, draw-replay rule, chain mirror
│   ├── swiss/           # Swiss events (wraps swiss-pairing crate): pairing, results, chain mirror
│   ├── blinks/          # Solana Blinks / actions API
│   ├── p2p_relay/       # Lobby JOIN_ACK mailbox
│   └── storage/         # SQLite-backed stores (tournaments, seat leases, money actions)
├── infrastructure/      # Router, auth middleware, admin sessions, database setup
├── db/                  # SQLite via SQLx
├── tasks/               # Background tasks (settlement, tournament scheduler and prizes, forfeits, anti-cheat)
├── telemetry/           # Prometheus setup
└── error.rs             # Unified error type
```

## Critical design points

**Transaction signing model**: Wallet-approved operations return unsigned transactions for the client to sign. Delegated moves and maintenance operations use validated session or service keys. Never accept player wallet secrets or expose backend keys in responses or logs. Persist session keys through the encrypted session store.

**Tournament state**: `signing/storage/tournament.rs` is the source of truth for live tournament data, persisted to SQLite (`tournaments` table, JSON blob per record) — it survives server restarts. The same DB also holds user sessions, profiles, and historical data.

**Money is USDC** (`signing/stake.rs`, `solana/usdc_accounts.rs`): stakes, fees, entry fees and prizes are USDC, held as whole units (one millionth) and shown to the cent with `xfchess_platform_api::money`. Rows and games from before USDC keep `currency = 'SOL'` and are never added to USDC totals. SOL is only what the server's own wallets hold for network costs.

**The server pays network costs** (`signing/sponsor.rs`): a player needs no SOL. The server builds the transaction for a named action (`/session/create`, `/game/{id}/action`, `/tournament/{id}/join`, Blinks), signs it as fee payer and sends it once the wallet has signed. It never signs a transaction a client sent in. `SPONSOR_WALLET_DAILY` and `SPONSOR_DAILY` limit it; actions in a game or event under way are exempt from the shared limit.

**Automatic settlement**: `tasks/settlement_worker.rs` scans active game sessions every 30s, reads the Game PDA on-chain, and auto-submits `finalize_game` (wager payout) once a result is committed — clients never have to call `/game/finalize`. `tasks/tournament_scheduler.rs::spawn_prize_distributor` cranks the permissionless `distribute_tournament_prizes` instruction when a tournament completes, pushing the sponsor's USDC prize (and a SOL prize left from an older event) to winners without claim transactions.

**Fair play hold** (`signing/fair_play.rs`): an event with prizes is not finished on chain until every game has a fair play result. Only the tournament authority can record the last result (the final, or `complete_swiss_tournament`), and claims and payouts fail before it, so the orchestrator holds the prizes by withholding that last transaction. `release_decision` says why an event is held: a game still waiting for analysis, not checked after every retry, sent for review or flagged, or ended before 10 half-moves; a database error also holds. Large events (500 USDC and up) also wait 48 hours for player reports and need an admin's approval. Admins act on held events through `GET /admin/tournament/held`, `approve-prize-release` and `keep-holding`; players only see `results_under_review`. `tournament_live.rs` proves on devnet that a held event cannot be claimed or paid out straight from the program.

**Fair play wager wait** (`signing/wager_hold.rs`, `tasks/settlement_worker.rs`): the program will not settle a finished wager (from a stake set in the settings) until its wager wait (24 hours on devnet) is over, unless the review key (`REVIEW_AUTHORITY_KEYPAIR`) signs. The settlement worker pays a game whose analysis is clean at once with that key, holds a flagged or review game on chain with `hold_game`, and otherwise lets the wait run out; after the wait anyone may settle. Admins decide held wagers through `GET /admin/dispute/wagers/held` and `POST /admin/dispute/wagers/{id}/decide`; an undecided hold pays as played after 7 days (`claim_stale_dispute`). `POST /admin/tournament/{id}/remove-from-prizes` takes a player out of an event's places before it ends; the next players move up. Deciding and removing need `ADMIN_TOKEN` too.

**Linked wallets and fair play cases** (`signing/linkage.rs`, `signing/fair_play_cases.rs`): the server records the device (seat claim) and network (seat claim, setup activation) each wallet played from, as keyed hashes, and a background job looks up on chain who first funded it. Wallets on the same device, or where one funded the other, are strongly linked: `/session/activate` refuses a wager between them (`linked_wallets:`), and an event keeps the second one out (`LinkedPlayer`). A shared network or funder is only shown on cases. Every finished game is recorded in `fair_play_results`; `check_finished_game` opens a case when linked wallets played for money or when the private detector's `judge_pair` finds the pair's games arranged, and joining an event with a rating limit runs `judge_form`. An open case holds the game's wager (`GameCheck::Case`) or the event's prizes (`HoldReason::OpenCases`) until an admin closes it (`/admin/anti-cheat/cases`, needs `ADMIN_TOKEN`), decides the held wager, or approves the event.

**Reviews, explanations and appeals** (`signing/fair_play_reviews.rs`): `GET /fair-play/reviews` shows a player each game or event of theirs under review (a held wager, an open case, an event whose prizes are held) or decided in the last 60 days, in plain words. While under review they may send up to three statements (`POST /fair-play/statement`); after a decision, one appeal within 14 days (`POST /fair-play/appeal`). Every decision a player is told (wager decided or paid after 7 days, removal from prizes, appeal decided) is a `decision` row in `fair_play_messages`. Admins read everything about a subject at `GET /admin/anti-cheat/case-file?subject=game:ID|event:ID`, write to players (`/admin/anti-cheat/messages`) and decide appeals (`/admin/anti-cheat/appeals`). The game shows reviews under Extras, Fair play.

**Game event log**: `signing/routes/game_log.rs` is a durable, ordered move/resign/draw/chat/session-info log served over Braid-HTTP 209 (`GET`/`PUT /game/:id/moves` and `/game/:id/chat`), backed by the `game_event_log` SQLite table plus an in-memory per-game `broadcast::Sender<BraidUpdate>` map (**not** `xfchess_braid_server::ResourceHub`/`AppendLog` — its JSON-Patch-wrapped bodies don't decode through `ChessSubscriber`, see the module doc comment for the regression test that proved it). It replaced `relay_bridge.rs`/`chat.rs` for move/resign/chat/session-info sync — those now push to subscribers instead of being polled, and survive a backend restart instead of being dropped. Direct P2P sync between clients (NAT traversal, QUIC) still goes over Iroh gossip via `braid-iroh`; this log is the durable backend-side fallback/catch-up path, not a replacement for gossip. `signing/p2p_relay/` is a **separate, still-live** poll-based mailbox for the lobby JOIN_ACK handshake only (pre-game, before a `game_id` exists) — it was never replaced and must not be deleted. Rooms are written through to SQLite (`p2p_relay_rooms`) and hydrated at startup (`server::run`), so a restart inside the 90s lobby TTL keeps open lobbies, pending handshakes and undelivered messages; a same-host re-announce is idempotent and another node cannot overwrite a live room. Wagered-game participant claims (`SessionInfo`) are cross-checked against on-chain `Game.white`/`black` (`signing/solana/game_participants.rs`) before being trusted into the roster, closing a first-claim-wins race.

**Seat leases** (`signing/storage/seat_lease.rs`, `/game/{id}/seat[/claim]`): one playing device per player per on-chain game. The newest device to claim a seat takes it over; `record_move` and game-log writes from a superseded device get `409 seat_superseded`, and once a seat is claimed a game-log write must also carry that wallet's JWT. Unclaimed seats keep the legacy behaviour for writes, but a relayed move needs the mover's claimed seat: the claim registers the device's `move_signer`, and the newest claim replaces it.

**Wallet identity, backend-verified**: `signing/routes/auth.rs`'s username/email/JWT login is an identity/UX layer on top of wallet identity — the wallet *is* the identity, and the game client fetches a JWT automatically on every wallet connection (`crates/xfchess-client-bevy/src/multiplayer/network/vps/client.rs`) before any session/lobby action. `require_relay_or_jwt` (`infrastructure/auth_middleware.rs`), which guards the session-key/move/finalize routes, **fails closed**: a request with neither a valid JWT nor a matching `RELAY_SHARED_SECRET` is rejected (401), not passed through. `record_move` lets a participant submit the other player's move (the game creator relays both sides), but only with that player's own signature over it (`signing/move_auth.rs`, message in `braid_chess::move_auth`): the mover's client signs the game, ply, move and the move it answers with its device key, registered as `move_signer` on its seat claim. The signature is published with the move in the Braid log (`MovePayload.auth`, so the gossip wire format is untouched) and the host reads it from there when it relays (`MoveRecorder` in `crates/xfchess-client-bevy/src/multiplayer/rollup/bridge/move_relay.rs`). The backend holds both players' session keys, so without this check one player could choose the other's moves. Covered by `record_move_relays_only_moves_the_mover_signed` (`signing/routes/main.rs`) and `dual_accept_auth_guards_signing_endpoints` (`tests/e2e_api.rs`).

**Seeker badge** (`signing/seeker_badge.rs`, `GET /api/auth/seeker-badge`): cosmetic only, never an input to money, eligibility or age checks. Reads the signed-in wallet's Seeker Genesis Token on mainnet (`SOLANA_MAINNET_RPC_URL`, else the public endpoint), caches the answer in `seeker_badges` (1 hour for owners, 10 minutes otherwise), records each token mint on one wallet at a time, and shows no badge on any failure.

**Admin auth** (`infrastructure/admin_session.rs`): the only admin credential is a session from `POST /admin/auth/login` (username + password checked against `ADMIN_USERS`, argon2 hashes made by `just admin-password <name>`), sent as `X-Admin-Session` and checked by `require_admin`. There are no admin API keys and no debug fallback; production refuses to start without a usable `ADMIN_USERS`. `ADMIN_TOKEN` is a separate second factor for dispute and refund actions.

**Feature flags**: `coverage` adds the route-observation middleware used by the coverage
tooling (`scripts/coverage/README.md`).

## Database

SQLite with SQLx 0.9, two databases: `sessions.db` and `vault.db` (identity/KYC), set by
`SESSION_DB_URL` and `VAULT_DB_URL` (`data/db/` locally, `/opt/xfchess/data/` on the VPS). Their
schema is in `services/backend/migrations/session/` and `services/backend/migrations/vault/`, one file per
area. The server applies it on every start; there is no `sqlx migrate` version table.
Every statement must be idempotent. A new column goes into its `CREATE TABLE` and into an
`ALTER TABLE … ADD COLUMN` after it. Rules: [MIGRATIONS.md](MIGRATIONS.md).
Tests get the schema from `migrate_session_db` / `migrate_vault_db`, not copied DDL.

## Testing

Uses `wiremock` for HTTP mocking and `tower` for in-process Axum testing. Integration tests that touch Solana should be run against devnet, not localnet.

```bash
cargo test -p backend
cargo test -p backend -- --test-threads=1   # if tests share SQLite state
```
