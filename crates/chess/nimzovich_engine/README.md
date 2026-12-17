# nimzovich_engine

The on-chain chess core of XFChess. The Solana program (`programs/xfchess-game`,
behind its `move-validation` feature) uses it to check every move. The game
client and backend do not link it: Stockfish is the only client AI and analysis
engine, and host-side rules come from `xfchess-rules`.

The crate also still carries the original minimax search (alpha-beta,
transposition table, iterative deepening, from the Salewski engine lineage).
It is kept for perft and tests and is not used by any application.

## Module map

| Module | Contents | Feature |
|--------|----------|---------|
| `on_chain.rs` | `CompactBoard` (packed board) and the on-chain entry points | always |
| `on_chain_moves.rs`, `on_chain_attack.rs` | Allocation-light move legality and attack tests | always |
| `on_chain_rules.rs` | Adapter from compact boards to `xfchess-adjudication` position keys | always |
| `on_chain_replay.rs` | `record_verified_move`: checks each legal move and the exact compact post-board | always |
| `move_gen/`, `board.rs`, `bitset.rs`, `types.rs` | Board representation and legal move generation | always |
| `api/`, `evaluation/`, `constants.rs`, `error.rs`, `utils.rs` | Engine entry points, static evaluation (PeSTO tables), shared types | always |
| `search/`, `hash.rs`, `see.rs`, `perft.rs` | Search, Zobrist transposition table, static exchange evaluation, perft | `search` |
| `pgn.rs`, `book.rs` | PGN import/export and the opening book | `std` |

`xfchess-adjudication` is re-exported as `nimzovich_engine::adjudication`.

## Build modes

- **Crate default: `["std", "search"]`.** The full engine, for tests and perft.
- **Default features off.** What the program builds: the workspace dependency
  sets `default-features = false` (plus `account-bytes`). The crate is
  `no_std` in this mode, and the `on_chain*` modules and move generation must
  stay allocator-free.

Keep the feature boundary clean: nothing under `on_chain*.rs` or the core
move-generation path may depend on `std`-only functionality. Check with:

```text
cargo check -p nimzovich_engine --no-default-features --locked
cargo test -p nimzovich_engine --locked
```

## Testing

Perft suites validate move generation. The on-chain path is also covered by the
program's tests in `programs/xfchess-game/tests`.
