# Shared crates

Shared library crates live under `crates/` and `tools/`. The client crates
(`xfchess-client-*`, `xfchess-platform-api`) are described in
[README.md](README.md). `xfchess` is the game package in `apps/xfchess-client`;
`backend` is `services/backend`.

## Crate inventory

| Crate | Path | Key constraint | Used by |
|-------|------|----------------|---------|
| `xfchess-rules` | `crates/chess/xfchess-rules` | Shakmaty rules, PGN/SAN and the contract-compatible board codec; no search | Game, client crates, backend, anti-cheat, Stockfish wrapper, `cu_benchmark` |
| `xfchess-stockfish` | `crates/chess/xfchess-stockfish` | Persistent native UCI worker with deadlines and cancellation | Game AI and analysis |
| `nimzovich_engine` | `crates/chess/nimzovich_engine` | Must build `no_std` with default features off | Solana program only (`xfchess-game`, `xfchess-game-sbf`) |
| `xfchess-adjudication` | `crates/chess/xfchess-adjudication` | `no_std`, allocation-free FIDE draw/claim/clock primitives; not a live feature yet | `nimzovich_engine`, `xfchess-rules` |
| `xfchess-anticheat` | `crates/anti-cheat/xfchess-anticheat` | Runs engine analysis of finished games and stores the verdicts | Backend |
| `xfchess-detector` | `crates/anti-cheat/xfchess-detector` | Placeholder for the private rules that judge those games; the deploy replaces it | Backend |
| `xfchess-client-compat` | `crates/solana/xfchess-client-compat` | Wire-format boundary between the current Solana SDK and stable Agave RPC | Game, client crates, backend, `cu_benchmark`, program tests |
| `braid-http` | `crates/network/braid-http` | Braid-HTTP 209 codec and reqwest client (imported from braid-reborn; see [network/UPSTREAM.md](network/UPSTREAM.md)) | Game, `braid-iroh`, `braid_chess`, `xfchess-braid-server` |
| `braid-iroh` | `crates/network/braid-iroh` | Iroh QUIC transport for Braid; no application types | Game, backend |
| `braid_chess` | `crates/network/braid_chess` | Typed chess messages and resources, plus the tournament vocabulary (`SwissMessage`, `TournamentResource`) | Game, backend |
| `xfchess-braid-server` | `crates/network/xfchess-braid-server` | Axum server and fan-out hub for HTTP-209 subscribe | Backend |
| `iroh-h3-axum`, `iroh-h3-client` | published crates, pinned in `braid-iroh` | HTTP/3 over Iroh. `braid-iroh`'s `proxy` feature mounts `iroh-h3-axum` on every node (`braid-iroh/src/node.rs`); `iroh-h3-client` backs the spectator TCP bridge (`crates/xfchess-client-bevy/src/multiplayer/systems/mesh.rs` sets `proxy_config: Some(..)`). The former in-tree forks were removed; do not re-vendor them. | `braid-iroh` |
| `swiss-pairing` | `crates/tournament/swiss-pairing` | FIDE Dutch Swiss pairing (simplified: no transposition/exchange search) | Backend, `cu_benchmark` |
| `cu_benchmark` | `tools/cu_benchmark` | Game-cost estimates, MagicBlock measurements and RPC probes | Standalone tool; backend tests only |

`programs/xfchess-game-sbf` is not a separate crate: it builds the same
`programs/xfchess-game/src/lib.rs` as a deployable SBF `cdylib`
(`just build-program`).

## Critical constraints

**On-chain chess stays `no_std`**: `programs/xfchess-game/src/chess_logic_on_chain.rs`
(behind the program's `move-validation` feature) pulls in `nimzovich_engine` with
default features off. In that build only the `on_chain*` modules and move
generation compile, with no `std`, no allocation and no search tables. An `std`
import on that path breaks the program build. Check it with
`cargo check -p nimzovich_engine --no-default-features`.

**Engine boundary**: Stockfish is the only client AI and analysis engine.
`nimzovich_engine` is contract-only. Host users of `xfchess-game` must disable
default features and use `no-entrypoint` plus the selected network environment;
do not enable `move-validation` in an application dependency.

**Braid protocol**: HTTP-209 is a streaming subscribe protocol. `braid-http`
holds the codec and native reqwest client; `braid-iroh` tunnels the same
protocol over QUIC; `xfchess-braid-server` is the Axum server and fan-out hub.
There is no CRDT/OT merge engine: XFChess is server-authoritative (JSON Patch
for tournament documents, an append-log for moves). Braid carries board and
tournament state; WebSocket carries auth and signalling. Do not conflate them.

**One write, two transports**: every tournament fact is written once, into a
`ResourceHub` resource. The hub fans that update out to HTTP-209 subscribers
(`/braid/*`, mounted in `services/backend/src/infrastructure/router.rs`) and,
through `ResourceHub::set_gossip_sink`, to P2P peers as the same versioned
update. Do not add a second publication path beside a hub write.

**The tournament Braid path has no consumer yet.** `/braid/tournament/{id}/*`
is served and tested, and the hub's updates reach gossip, but nothing
subscribes: the website has no Braid client, and the game's
`spawn_swiss_subscription`
(`crates/xfchess-client-bevy/src/multiplayer/solana/tournament/swiss.rs`) is
defined and never called.

**Transport crates hold no application vocabulary**: `braid-iroh` carries Braid
over QUIC and nothing else. Game- and tournament-specific message types belong
in `braid_chess`.

## Adding a shared crate

1. Create `crates/<area>/<name>/Cargo.toml` and `src/lib.rs`, and add the path
   to `members` in the root `Cargo.toml`.
2. Add it to `[workspace.dependencies]` in the root `Cargo.toml` as
   `{ path = "crates/<area>/<name>" }`.
3. Depend on it with `<name>.workspace = true` in each consuming crate.
4. Exclude a crate from the workspace only if it must not be compiled by
   default. An excluded crate cannot inherit `workspace = true` dependencies, so
   excluding trades drift protection for build time.
