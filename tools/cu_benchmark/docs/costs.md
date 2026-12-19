# Game costs and live measurements

```powershell
cargo run -p cu_benchmark -- --estimate tools/cu_benchmark/scenarios/games.json
cargo run -p cu_benchmark -- --estimate workload.json --quote-rent --export costs.json
cargo run -p cu_benchmark --bin inspect -- <account-public-key>
```

`--estimate` runs without keys or transactions. `--quote-rent` reads
`getMinimumBalanceForRentExemption` for each allocated account size. Set
`SOLANA_RPC_URL` for the target cluster and `ER_RPC_URL` for its MagicBlock endpoint.
No endpoint is required for an entirely offline estimate.

For Triton's account-specific priority price, add `--priority-percentile 5000
--writable-account <pubkey>` (repeat for each writable account). This uses Triton's
percentile extension, then takes the median across returned slots and applies that
price to every modeled transaction. Use separate workloads for unrelated write
sets and an endpoint that implements Triton's percentile extension. The JSON
records the samples and final inputs; RPC errors or empty samples fail without
substituting a price.

## Workloads

Each variant supplies a game count, transaction batches, allocated account sizes,
and delegation deposits/commit counts. Counts apply per game unless `shared` is
true; shared setup is charged once across the variant. Accounts already present
are omitted. Account closures refund only that account's specified rent.

The example compares settlement-only commits, checkpoints every ten plies, and
shared shard allocation. Its game (365), session (92), and shard (4765) byte sizes
come from the current program layouts, including the discriminator. Rent inputs
illustrate Solana's default rent schedule; the 6,000,000-lamport delegation
deposit is a scenario assumption, not a queried deposit. Transaction budgets are explicit
assumptions, not simulated CU measurements. Existing profiles are assumed; escrow,
new profiles, session funding transfers and other setup must be added for a full
lifecycle budget. Use allocated capacity, not serialized used bytes, for rent.

Outputs distinguish nonrefundable fees, retained storage, deposits/refunds, and
funding before refunds. Funding is cumulative, not peak simultaneous capital.
Estimate JSON is tagged `kind: "estimate"` and preserves the effective workload
under `assumptions`, plus rent and priority-quote provenance. Review those inputs
alongside every total; live reports do not automatically calibrate the model.
Money uses integer lamports; only amortized per-game presentation uses decimals.
Normal ER transaction fees are currently zero. More moves change ER load;
checkpoint frequency changes per-account commit charges. Include validator
auto-commits in the successful normal-commit count; moves are not commits. Model each delegated
account separately when commit histories differ. Base Action CU lists describe
one bundle; the sum is rounded once. Include Solana fees for app-paid top-ups,
but exclude validator-paid commits to avoid charging operator costs to the app.
Wagers, prizes and RPC subscriptions are separate cashflow/operating costs.

## Fee provenance

Reviewed 2026-10-10 against [Solana fees](https://solana.com/docs/core/fees),
[Triton priority quotes](https://docs.triton.one/chains/solana/improved-priority-fees-api),
and [MagicBlock fee economics](https://docs.magicblock.gg/pages/ephemeral-rollups-ers/introduction/fees-and-commit-economics).

- `current`: session 3,000,000; subsequent commits 1,000,000 lamports. Source:
  [delegation-program 3a6fbe2](https://github.com/magicblock-labs/delegation-program/blob/3a6fbe210530ab912257aa485626f387e294748a/dlp-api/src/consts.rs).
- `legacy`: session 300,000; subsequent commits 100,000 lamports. Source:
  [6898ef4](https://github.com/magicblock-labs/delegation-program/blob/6898ef4b82ba1f2b6fbb5d91eca578729edbbeb8/dlp-api/src/consts.rs).
- Runtime assumptions: [magicblock-validator b38979d](https://github.com/magicblock-labs/magicblock-validator/tree/b38979db27715fdff7346b4bcf0829d5158f96d9):
  ten normal commits without a delegated payer; 100,000 lamports per account from
  commit 26 with one; Base Actions 50,000 micro-lamports/CU; callbacks 5,000;
  ephemeral storage `(bytes + 60) * 32`. Top-up setup is separately 300,000.

MagicBlock's docs link an older delegation revision despite describing current
prices. Select the profile matching your deployment; these profiles do not detect
cluster versions. Legacy changes deposit rates only and retains the reviewed
runtime assumptions. Deposit charges are capped at the record + metadata balance.
The final commit-and-undelegate counts as a commit. The application's 300,000
reimbursement constant is contract accounting, not evidence of provider pricing.

## Live measurements

```powershell
cargo run -p cu_benchmark -- --init
cargo run -p cu_benchmark -- --live --mode 1v1 --export measured
cargo run -p cu_benchmark -- --live --mode swiss --size 16
cargo run -p cu_benchmark -- --live --mode swiss --size 8 --tournament-workload full-games --export measured
cargo run -p cu_benchmark -- --live --mode single-elim --size 2 --tournament-workload full-games --export measured
```

Live modes sign and send transactions with the keypairs in the keys folder (`XFCHESS_KEYS_DIR`, default `~/.xfchess/keys`).
Reports fetch actual `meta.fee`, CU, requested budget and payer balances from each
recorded signature. Missing metadata remains unknown and coverage is reported;
failed landed transactions retain their fees. Payer balance deltas include wagers,
rent and transfers, so they are not a game-fee total. Wallet provisioning,
reclamation and unrecorded failures are outside report coverage.

Live JSON has `kind: "live_measurement"`, an explicit `scope.workload`, and
`scope.fee_basis: "recorded_transactions_only"`. The workload is
`game_lifecycle`, `synthetic_tournament_results` or
`tournament_game_lifecycles`, selected by the executed flow. The
`metadata_coverage` object counts recorded transactions and independently counts
transactions with fee, CU and payer-balance metadata. Complete fee coverage does
not establish complete CU or cashflow coverage; each missing category produces
its own warning. These coverage counts concern recorded signatures only.

Swiss and elimination default to `--tournament-workload synthetic`. That mode
exercises tournament setup, result reporting and payouts using synthetic match
results. Its reports explicitly exclude per-pairing gameplay from their scope.

Choose `--tournament-workload full-games` to execute each actual pairing through
game creation, player sessions, delegation, legal ER moves, result verification,
undelegation and finalization before recording the tournament result. Each game
uses four-ply Fool's Mate (`f2f3 e7e5 g2g4 d8h4`); the verified black win determines
the reported result and advancing player. Byes require no game.

Full-game mode runs these short scripted games sequentially. It exercises each
match's transaction lifecycle; it does not represent typical human game lengths,
parallel player capacity, backend/client load or automatic clock-crank recovery.
Auto-session and recovery accounts remain allocated because the flow has no
close instruction for them; retain their rent when budgeting. Full-game reports
still cover only recorded transactions and do not turn payer balance changes
into a complete tournament cost.

Use workload variants to model longer games, retained storage and unrecorded
funding, or [system workloads](system.md) for backend gameplay throughput.
See [RPC probes](rpc.md) for infrastructure measurements.
