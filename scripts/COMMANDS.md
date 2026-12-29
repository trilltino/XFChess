# Commands

Use the root `justfile` as the command menu on Windows. Install with
`cargo install just`, then run `just` from the repository to list tasks.
Scripts here implement workflows that need more than a few commands, grouped as
`build/` (package, release, Anchor, Linux, Android prep), `ci/` (CI checks), `dev/`
(local launchers and cleanup) and `verify/` (devnet and load checks), plus `coverage/`.
The RPC load test requires PowerShell 7 (`pwsh`) for parallel requests.

| Task | Command |
| --- | --- |
| Play-test on the devnet server / desktop admin | `just dev` (`just dev2` for two players, `just dev3` for three) / `just admin` |
| Same stack with a server on this PC (server work) | `just dev-local` / `just dev2-local` |
| Debug Rust builds / full local release build | `just build` / `just build-all` |
| Android release APK / Linux game folder | `just build-android` / `just build-linux` |
| Solana binary / Docker Anchor build with IDL | `just build-program` / `just build-program-docker` |
| Solana deploy via native Anchor / Docker | `just deploy-devnet` / `just deploy-program-docker` |
| Verify devnet program matches local build | `just verify-program` (add `-Build` to rebuild) |
| Local Windows package with backend | `just package local` (add `-Debug` for a fast build) |
| Windows package using a remote backend | `just package dev` (add `-BackendUrl https://your-host`) |
| Push a release tag / release then deploy VPS | `just release` / `just release -Deploy` |
| Stop local services / close wallet popups only | `just kill` / `just kill-wallets` |
| Clear `target/` if it is over 30 GB / do that daily on this PC | `just cap-target` (add `-DryRun` to preview) / `just cap-target-daily` |
| Eight tournament participants | `just dev8` |
| Signing diagnostics / RPC load test | `just wallet-logs` / `just test-triton` |
| Optional local monitoring | `just monitoring` |

`build-all` includes the wallet, admin and web UIs plus the local Rust release
binaries. Build the on-chain program separately with `build-program`.
Android builds require the SDK, NDK, JDK and cargo-ndk described in
[INSTALLATION.md](../INSTALLATION.md#building-the-android-app); Android releases
are covered in [OPERATIONS.md](../infra/ops/OPERATIONS.md#android-releases).

Packages land in `release/local` or `release/dev`, with a `launch.bat` entry
point. Local packages include a copy of `services/backend/.env` and supply missing
development secrets in the staged copy; keep that package private. Remote
packages default to `https://xfchess.com`. Put the Windows engine at
`apps/xfchess-client/assets/bin/stockfish.exe`; packaging includes it with the assets when present.
Installable public releases are built by CI and require the engine.

`release` defaults to pushing the branch and tag. `-Deploy` waits for the
release workflow, checks its Chrome OS and Android assets, then calls `infra/ops/scripts/deploy.ps1`.
Use `-DryRun` to preview; `-Version vX.Y.Z` selects a version. The scripts
remain directly callable with PowerShell for parameters containing spaces.

The former `build*.bat`, `run_offline.bat`, and `start-tournament-admin.bat`
entry points are replaced by the recipes above. The two Anchor Docker
scripts are merged into `build/anchor.ps1`; both package variants into `build/package.ps1`;
both release variants into `build/release.ps1`; wallet cleanup into
`dev/kill_stale_xfchess_dev.ps1 -WalletOnly`.
