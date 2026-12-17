# XFChess

XFChess is a free, open source 3D chess game. Play offline, against Stockfish,
or online against other players over peer-to-peer connections. Optional wagered
games and tournaments settle on Solana. The beta runs on Solana devnet, so all
wagers use play money.

Installers for Windows, macOS, Linux, Chrome OS and Android are on the
[releases page](https://github.com/trilltino/XFChess/releases); see
[INSTALLATION.md](INSTALLATION.md).

## Documentation

| Document | Covers |
|----------|--------|
| [INSTALLATION.md](INSTALLATION.md) | Installing and running the game, wallets, building the Android app |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Development setup and validation |
| [scripts/COMMANDS.md](scripts/COMMANDS.md) | The `just` command menu, packaging and releases |
| [infra/ops/OPERATIONS.md](infra/ops/OPERATIONS.md) | Server setup, deployment, monitoring and backups |
| [crates/README.md](crates/README.md), [crates/LIBRARIES.md](crates/LIBRARIES.md) | Client crate layout and shared libraries |
| [SECURITY.md](SECURITY.md) | Reporting vulnerabilities |

## Layout

The repository root is a virtual Cargo workspace:

- `apps/`: the game (`xfchess-client`, desktop and Android), the desktop wallet
  and admin app (`tauri`), the Android project (`android`) and the website
- `services/backend`: the API server
- `programs/xfchess-game`: the Solana program
- `crates/`: shared Rust libraries
- `infra/`: deployment and server configuration
- `tools/cu_benchmark`: cost and capacity benchmarks

Development commands use `just` (`cargo install just`). Run `just` to list
tasks, `just dev` to play-test against the devnet server, or `just build-all`
for a local release build.

## Licence

XFChess is licensed under [AGPL-3.0-or-later](LICENSE). The rules the server uses to
detect cheating are the one private part. Downloads include Stockfish
and other third-party software under their own licences; see
[THIRD_PARTY.txt](apps/xfchess-client/assets/licenses/THIRD_PARTY.txt).
