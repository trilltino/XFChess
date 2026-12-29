# XFChess tasks. Install with cargo install just; run just to list commands.

set windows-shell := ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command"]

# Load secrets from untracked .env; defaults are for local development only.
set dotenv-load := true

# The server the dev commands and debug builds use: the devnet one, where money is play
# money. Today that is the live server. When xfchess.com moves to mainnet, change this to
# the devnet server's address, with DEVNET_SERVER_URL in crates/xfchess-client-network and
# apps/tauri/src/wallet/mod.rs.
devnet_server := "https://xfchess.com"
# A server on this PC, used only by the -local commands (server work).
local_server  := "http://127.0.0.1:8090"

# Public, non-secret config (safe to keep inline)
export BACKEND_URL             := devnet_server
export SIGNING_SERVICE_URL     := devnet_server
export ER_RPC_URL              := "https://devnet.magicblock.app"
export MAGIC_BLOCK_RPC_URL     := "https://devnet.magicblock.app"
export PROGRAM_ID              := "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N"
export TOURNAMENT_FEE_RECIPIENT    := "uLgR6Nx4KqQobj6e2mQUPeWQpMUauDRc2oz6wZg3Y6C"
export RUST_LOG                := "info"

# Secrets (sourced from .env; fallbacks are non-production)
export SOLANA_RPC_URL          := env_var_or_default("SOLANA_RPC_URL", "https://api.devnet.solana.com")
export SOLANA_RPC_FALLBACK_URL := env_var_or_default("SOLANA_RPC_FALLBACK_URL", "https://api.devnet.solana.com")
export HELIUS_API_KEY          := env_var_or_default("HELIUS_API_KEY", "")
export JWT_SECRET              := env_var_or_default("JWT_SECRET", "0000000000000000000000000000000000000000000000000000000000000000")
export IDENTITY_ENCRYPTION_KEY := env_var_or_default("IDENTITY_ENCRYPTION_KEY", "0000000000000000000000000000000000000000000000000000000000000000")
export IDENTITY_SALT           := env_var_or_default("IDENTITY_SALT", "1111111111111111111111111111111111111111111111111111111111111111")
export FEE_PAYER_KEYS          := env_var_or_default("FEE_PAYER_KEYS", "")
export VPS_AUTHORITY_KEY       := env_var_or_default("VPS_AUTHORITY_KEY", "")
export KYC_AUTHORITY_KEY       := env_var_or_default("KYC_AUTHORITY_KEY", "")

# Debug build dir (fast local iteration)
bin := "target/debug"


# List all available recipes
default:
    @just --list

# Reclaim target/ space without losing the compiled dependencies (Bevy etc.):
# drops the incremental cache, our own crates' artifacts and anything untouched for 14 days.
trim:
    cargo sweep --time 14 .
    if (Test-Path target/debug/incremental) { Remove-Item -Recurse -Force target/debug/incremental }
    cargo clean -p xfchess -p backend -p xfchess-tauri -p xfchess-game

# Delete old build output if target/ is over 30 GB (keeps target/deploy). Try: just cap-target -DryRun
cap-target *args:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/dev/cap_target.ps1 {{args}}

# Run cap-target every day on this PC (undo: just cap-target -Uninstall)
cap-target-daily:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/dev/cap_target.ps1 -Install

# Stop all running XFChess processes (PID file first, then port owner, then name)
kill:
    powershell -NoProfile -ExecutionPolicy Bypass -File "scripts/dev/kill_stale_xfchess_dev.ps1"

# Close only stale wallet browser popups
kill-wallets:
    powershell -NoProfile -ExecutionPolicy Bypass -File "scripts/dev/kill_stale_xfchess_dev.ps1" -WalletOnly


# Build backend signing-server (debug)
build-backend:
    cargo build -p backend --bin signing-server

# Build game client with Solana features (debug). `tournaments` is dev-only for now:
# release.yml and build-release leave it out, so public builds hide those screens.
build-game:
    cargo build --bin xfchess --features solana,tournaments

# Build Tauri host (debug) without the tournament admin panel. Only `just admin` and
# `just admin-dev` build it in (build-tauri-admin); release.yml never does.
build-tauri:
    cargo build -p xfchess-tauri

# Tauri host with the `tournament-admin` feature, for `just admin` / `just admin-dev` only.
build-tauri-admin:
    cargo build -p xfchess-tauri --features tournament-admin

# Build all Rust binaries (debug)
build: build-backend build-game build-tauri

# Release build of everything (local use only — NOT what release.yml ships)
build-release:
    cargo build -p backend --bin signing-server --release
    cargo build --bin xfchess --features solana --release
    cargo build -p xfchess-tauri --release

# Build the local release stack, including wallet and web UIs
build-all: build-wallet-ui-force build-release build-web

# Android (`just build-android`) and Linux (`just build-linux`) stay separate.
# Build everything local: UIs, release services/backend/game/Tauri host, and the on-chain program
king: build-all build-program

# Cross-compile the arm64 game library, then assemble the release APK
# (signed when XFCHESS_KEYSTORE_PATH and friends are set, otherwise unsigned)
build-android:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 apk -Abi arm64 -Release

# Compile-check the game library for arm64 phones and the x86_64 emulator
android-check:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 check

# One-time: install the Android emulator + Android 15 x86_64 image and create AVD "xfchess"
android-emulator-setup:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 emulator-setup

# Start the "xfchess" emulator with host GPU acceleration
android-emulator:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 emulator

# Build x86_64 debug, install on the running emulator and start the game
android-emu:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 install -Abi x86_64

# Build arm64 debug, install on the USB-connected phone and start the game
android-phone:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 install -Abi arm64

# Follow the running game's logcat on the connected emulator or phone
android-log:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 log

# Build and install Solana Mobile's mock MWA wallet (for wallet testing on the emulator)
android-mock-wallet:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/android.ps1 mock-wallet

# Build and extract a Linux game folder via Docker
build-linux:
    cmd /c scripts\build\build_linux.bat

# Stage a Windows folder: local includes backend; dev uses a remote backend
package target="local" *args:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/package.ps1 -Target {{target}} {{args}}

# Push branch + release tag; add -Deploy to wait for CI and deploy the VPS
release *args:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/release.ps1 {{args}}

# Build wallet UI (only if dist is missing or forced)
build-wallet-ui:
    @$ui = "apps/tauri/wallet-ui"; \
     $built = Get-Item "$ui/dist/index.html" -ErrorAction SilentlyContinue; \
     $changed = $null; \
     if ($built) { $changed = Get-ChildItem "$ui/src", "$ui/public", "$ui/index.html", "$ui/package.json", "$ui/package-lock.json", "$ui/vite.config.ts", "$ui/tsconfig.json", "$ui/.env" -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -gt $built.LastWriteTime } | Select-Object -First 1 }; \
     if (-not $built -or $changed) { \
        Write-Host "[BUILD] Building Wallet UI..." -ForegroundColor Cyan; \
        Set-Location $ui; npm install; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; npm run build; exit $LASTEXITCODE \
     } else { \
        Write-Host "[BUILD] Wallet UI dist is up to date, skipping" \
     }

# Build tournament admin UI dist (only if missing) — served by the Tauri shell
build-admin-ui:
    @if (-not (Test-Path "apps/tauri/tournament-admin/dist")) { \
        Write-Host "[BUILD] Building Tournament Admin UI..." -ForegroundColor Cyan; \
        Set-Location apps/tauri/tournament-admin; npm install; npm run build; Set-Location ../.. \
    } else { \
        Write-Host "[BUILD] Tournament Admin dist exists, skipping (run 'just build-admin-ui-force' to rebuild)" \
    }

# Force-rebuild tournament admin UI
build-admin-ui-force:
    Set-Location apps/tauri/tournament-admin; npm ci; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; npm run build; exit $LASTEXITCODE

# Admin panel with hot reload on :5176 via XFCHESS_ADMIN_DEV_URL
admin-dev: build-tauri-admin
    @$root = (Get-Location).Path; \
     $bin = "{{bin}}"; \
     if (-not (netstat -aon | Select-String ":5176.*LISTENING")) { \
         Write-Host "[ADMIN-DEV] Starting Vite dev server on :5176" -ForegroundColor Cyan; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -Command Set-Location '$root\apps\tauri\tournament-admin'; npm install; npm run dev" -WindowStyle Normal; \
         Start-Sleep -Seconds 4 \
     } else { \
         Write-Host "[ADMIN-DEV] Vite already running on :5176" -ForegroundColor Green \
     }; \
     Write-Host "[ADMIN-DEV] Launching desktop window against the dev server" -ForegroundColor Cyan; \
     $env:XFCHESS_ADMIN_DEV_URL = 'http://localhost:5176'; \
     $env:XFCHESS_OPEN_ADMIN = '1'; \
     & "./{{bin}}/xfchess-tauri.exe"

# Install web frontend dependencies (only if node_modules is missing)
build-web-ui:
    @if (-not (Test-Path "apps/website/node_modules/.bin/vite")) { \
        Write-Host "[BUILD] Installing Web Frontend dependencies..." -ForegroundColor Cyan; \
        Set-Location apps/website; npm install; Set-Location ../.. \
    } else { \
        Write-Host "[BUILD] Web Frontend node_modules exists, skipping" \
    }

# Force-rebuild wallet UI
build-wallet-ui-force:
    Set-Location apps/tauri/wallet-ui; npm ci; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; npm run build; exit $LASTEXITCODE

# Build web frontend (production)
build-web:
    Set-Location apps/website; npm ci; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; npm run build; exit $LASTEXITCODE


# Run backend only (builds first)
backend: build-backend
    @Write-Host "[BACKEND] Starting signing-server on :8090" -ForegroundColor Cyan
    Set-Location services/backend; ../../{{bin}}/signing-server.exe

# Run game client only (builds first)
game: build-game
    @Write-Host "[GAME] Starting XFChess against {{devnet_server}}" -ForegroundColor Cyan
    Remove-Item Env:SOLANA_RPC_URL, Env:HELIUS_API_KEY -ErrorAction SilentlyContinue; ./{{bin}}/xfchess.exe

# Build game with Tracy profiling instrumentation (debug + trace_tracy)
build-profile:
    cargo build --bin xfchess --features profile

# Launch Tracy profiler then the instrumented game (they auto-connect)
# Tracy download: C:\Users\isich\Downloads\windows-0.13.1\Tracy.exe
profile: build-profile
    @Write-Host "[PROFILE] Starting Tracy profiler..." -ForegroundColor Magenta
    @Start-Process "C:\Users\isich\Downloads\windows-0.13.1\tracy-profiler.exe"
    @Start-Sleep -Seconds 2
    @Write-Host "[PROFILE] Starting instrumented game (trace_tracy)..." -ForegroundColor Magenta
    @Write-Host "[PROFILE] Make a move to reproduce the stutter — watch for the spike in Tracy" -ForegroundColor Yellow
    ./{{bin}}/xfchess.exe

# Run web frontend dev server; its /api goes to the devnet server (XFCHESS_DEV_BACKEND overrides)
web:
    Set-Location apps/website; npm run dev

# Open the admin desktop window after rebuilding its UI; admin-dev enables HMR
admin: build-admin-ui-force build-tauri-admin
    @$root = (Get-Location).Path; \
     $bin = "{{bin}}"; \
     try { \
        Invoke-RestMethod -Method Post -Uri "http://localhost:7454/api/open-tournament-admin" -TimeoutSec 2 -ErrorAction Stop | Out-Null; \
        Write-Host "[ADMIN] Opened admin window in the running Tauri shell" -ForegroundColor Green \
    } catch { \
        Write-Host "[ADMIN] Launching Tauri shell with admin window" -ForegroundColor Cyan; \
        $env:XFCHESS_OPEN_ADMIN = '1'; \
        & "./{{bin}}/xfchess-tauri.exe" \
    }

# Print the ADMIN_USERS line for an admin account (asks for the password); paste it into services/backend/.env and restart the backend
admin-password name:
    cargo run -q -p backend --bin admin_password -- {{name}}

# Show the contract's minimum stake and platform fee, or set them: just wager-prices 2.00 0.25
wager-prices *args:
    cargo run -q -p backend --bin wager_prices -- {{args}}

# Run a server on this PC and the website against it (for e2e web testing, e.g. sign up)
web-stack: kill build-backend build-web-ui
    @Write-Host "" -ForegroundColor White
    @Write-Host "========================================" -ForegroundColor Cyan
    @Write-Host " XFChess Web Stack (backend + web)" -ForegroundColor Cyan
    @Write-Host "========================================" -ForegroundColor Cyan
    @$wt = (Get-Command wt -ErrorAction SilentlyContinue).Source; \
     if (-not $wt) { $cand = "$env:LOCALAPPDATA\Microsoft\WindowsApps\wt.exe"; if (Test-Path $cand) { $wt = $cand } }; \
     $bin = "{{bin}}"; \
     $root = (Get-Location).Path; \
     if ($wt) { \
         Write-Host "[LAUNCH] Using Windows Terminal tabs" -ForegroundColor Green; \
         & $wt -w 0 nt --title "Backend" -d "$root/services/backend" powershell -NoProfile -NoExit -Command "& '$root/$bin/signing-server.exe'"; \
         Start-Sleep -Seconds 2; \
         & $wt -w 0 nt --title "Web Frontend" -d "$root/apps/website" powershell -NoProfile -NoExit -Command "`$env:XFCHESS_DEV_BACKEND='{{local_server}}'; npm run dev" \
     } else { \
         Write-Host "[LAUNCH] Windows Terminal not found, using separate windows" -ForegroundColor Yellow; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -Command Set-Location '$root/services/backend'; & '$root/$bin/signing-server.exe'" -WindowStyle Normal; \
         Start-Sleep -Seconds 2; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -Command `$env:XFCHESS_DEV_BACKEND='{{local_server}}'; Set-Location '$root/apps/website'; npm run dev" -WindowStyle Normal \
     }
    @Write-Host ""
    @Write-Host "Backend:      {{local_server}}" -ForegroundColor White
    @Write-Host "Web Frontend: http://localhost:5173" -ForegroundColor White
    @Write-Host "========================================" -ForegroundColor Cyan


# Run the CLI RPC benchmark — text output, no GUI (uses $SOLANA_RPC_URL from .env)
viz-bench:
    cargo run -p cu_benchmark --bin triton-bench -- read-load


# Build everything then launch full local stack (uses Windows Terminal tabs if available)
# Launch the game, wallet app and website against the devnet server (Windows Terminal tabs if
# available). No server runs on this PC: the game reads Solana through the server, as players' do.
# For server work use dev-local.
dev: kill build-game build-tauri build-wallet-ui build-web-ui
    @Write-Host "" -ForegroundColor White
    @Write-Host "========================================" -ForegroundColor Cyan
    @Write-Host " XFChess Dev (devnet server)" -ForegroundColor Cyan
    @Write-Host "========================================" -ForegroundColor Cyan
    @$wt = (Get-Command wt -ErrorAction SilentlyContinue).Source; \
     if (-not $wt) { $cand = "$env:LOCALAPPDATA\Microsoft\WindowsApps\wt.exe"; if (Test-Path $cand) { $wt = $cand } }; \
     $bin = "{{bin}}"; \
     $root = (Get-Location).Path; \
     $tmp = Join-Path $env:TEMP 'XFChess-dev'; \
     New-Item -ItemType Directory -Force -Path $tmp | Out-Null; \
     $env_live = "Remove-Item Env:SOLANA_RPC_URL, Env:HELIUS_API_KEY -ErrorAction SilentlyContinue; `$env:SIGNING_SERVICE_URL='{{devnet_server}}'; `$env:BACKEND_URL='{{devnet_server}}'; `$env:RUST_LOG='{{RUST_LOG}}'; `$env:XFCHESS_WEB_URL='http://localhost:5173'"; \
     Set-Content -Path "$tmp\dev-tauri.ps1" -Value "$env_live; Set-Location '$root'; & '$root/$bin/xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev-game.ps1"  -Value "$env_live; Set-Location '$root'; & '$root/$bin/xfchess.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev-web.ps1"   -Value "`$env:XFCHESS_DEV_BACKEND='{{devnet_server}}'; Set-Location '$root/apps/website'; npm run dev" -Encoding utf8; \
     if ($wt) { \
         Write-Host "[LAUNCH] Using Windows Terminal tabs" -ForegroundColor Green; \
         & $wt -w 0 nt --title "Wallet UI" -d "$root/apps/tauri/wallet-ui" powershell -NoProfile -NoExit -Command "npm run dev"; \
         Start-Sleep -Seconds 1; \
         & $wt -w 0 nt --title "Tauri" -d "$root" powershell -NoProfile -NoExit -File "$tmp\dev-tauri.ps1"; \
         Start-Sleep -Seconds 1; \
         & $wt -w 0 nt --title "Game" -d "$root" powershell -NoProfile -NoExit -File "$tmp\dev-game.ps1"; \
         & $wt -w 0 nt --title "Web Frontend" -d "$root" powershell -NoProfile -NoExit -File "$tmp\dev-web.ps1" \
     } else { \
         Write-Host "[LAUNCH] Windows Terminal not found, using separate windows" -ForegroundColor Yellow; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -Command Set-Location '$root/apps/tauri/wallet-ui'; npm run dev" -WindowStyle Normal; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev-tauri.ps1'" -WindowStyle Minimized; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev-game.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev-web.ps1'" -WindowStyle Normal \
     }
    @Write-Host ""
    @Write-Host "Server:           {{devnet_server}} (devnet, play money)" -ForegroundColor White
    @Write-Host "Wallet UI (dev):  http://localhost:5174" -ForegroundColor White
    @Write-Host "Wallet Bridge:    http://localhost:7454" -ForegroundColor White
    @Write-Host "Web Frontend:     http://localhost:5173 (its /api goes to the server)" -ForegroundColor White
    @Write-Host "========================================" -ForegroundColor Cyan

# Two game instances (P1 and P2 windows, each with tabs) against the devnet server; P1 also opens
# the tournament admin panel, which signs in to the live server. For server work use dev2-local.
dev2: kill build-game build-tauri-admin build-wallet-ui build-admin-ui build-web-ui
    @$root = (Get-Location).Path; \
     $bin = ("{{bin}}" -replace '/', '\'); \
     $tmp = Join-Path $env:TEMP 'XFChess-dev'; \
     New-Item -ItemType Directory -Force -Path $tmp | Out-Null; \
     $env_live = "Remove-Item Env:SOLANA_RPC_URL, Env:HELIUS_API_KEY -ErrorAction SilentlyContinue; `$env:SIGNING_SERVICE_URL='{{devnet_server}}'; `$env:BACKEND_URL='{{devnet_server}}'; `$env:RUST_LOG='{{RUST_LOG}}'; `$env:XFCHESS_WEB_URL='http://localhost:5173'"; \
     Set-Content -Path "$tmp\dev2-wallet-p1.ps1" -Value "Set-Location '$root\apps\tauri\wallet-ui'; npm run dev" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-tauri-p1.ps1"  -Value "$env_live; `$env:XFCHESS_OPEN_ADMIN='1'; Set-Location '$root'; & '$root\$bin\xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-game-p1.ps1"   -Value "$env_live; `$env:XFCHESS_NODE_KEY_PATH='$tmp\node_key_p1'; Set-Location '$root'; & '$root\$bin\xfchess.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-web.ps1"        -Value "`$env:XFCHESS_DEV_BACKEND='{{devnet_server}}'; Set-Location '$root\apps\website'; npm run dev" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-wallet-p2.ps1" -Value "`$env:VITE_BRIDGE_PORT='7474'; Set-Location '$root\apps\tauri\wallet-ui'; npx vite --port 5175" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-tauri-p2.ps1"  -Value "$env_live; `$env:XFCHESS_WALLET_PORT='7474'; `$env:XFCHESS_WALLET_URL='http://localhost:5175'; Set-Location '$root'; & '$root\$bin\xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-game-p2.ps1"   -Value "$env_live; `$env:XFCHESS_WALLET_PORT='7474'; `$env:XFCHESS_NODE_KEY_PATH='$tmp\node_key_p2'; Set-Location '$root'; & '$root\$bin\xfchess.exe'" -Encoding utf8; \
     $wt = (Get-Command wt -ErrorAction SilentlyContinue).Source; \
     if (-not $wt) { $cand = "$env:LOCALAPPDATA\Microsoft\WindowsApps\wt.exe"; if (Test-Path $cand) { $wt = $cand } }; \
     if ($wt) { \
         Write-Host "[ P1 ] Opening Player 1 window..." -ForegroundColor Cyan; \
         cmd /c "`"$wt`" -w new nt --title `"Wallet UI`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-wallet-p1.ps1`" ; nt --title Tauri -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-tauri-p1.ps1`" ; nt --title Game -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-game-p1.ps1`" ; nt --title `"Web Frontend`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-web.ps1`""; \
         Start-Sleep -Seconds 2; \
         Write-Host "[ P2 ] Opening Player 2 window..." -ForegroundColor Yellow; \
         cmd /c "`"$wt`" -w new nt --title `"Wallet UI`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-wallet-p2.ps1`" ; nt --title Tauri -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-tauri-p2.ps1`" ; nt --title Game -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-game-p2.ps1`"" \
     } else { \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-wallet-p1.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-tauri-p1.ps1'" -WindowStyle Minimized; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-game-p1.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-web.ps1'" -WindowStyle Normal; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-wallet-p2.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-tauri-p2.ps1'" -WindowStyle Minimized; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-game-p2.ps1'" -WindowStyle Normal \
     }
    @Write-Host "  Server: {{devnet_server}} (devnet, play money)" -ForegroundColor White
    @Write-Host "  [P1] Wallet UI :5174  Bridge :7454  (window: XFChess P1)" -ForegroundColor Cyan
    @Write-Host "  [P2] Wallet UI :5175  Bridge :7474  (window: XFChess P2)" -ForegroundColor Yellow
    @Write-Host "  Web Frontend: http://localhost:5173 (its /api goes to the server)" -ForegroundColor White
    @Write-Host "  Tournament Admin: opens from P1; sign in to LIVE SERVER with your admin account" -ForegroundColor Green

# P1 and P2 are dev2's players. P3's wallet page is the built wallet UI served by its own bridge
# (:7494), because a bridge accepts only the 5174 and 5175 dev servers besides itself.
# Three players (P1, P2, P3) and the admin panel against the devnet server, for 3-player events.
dev3: kill build-game build-tauri-admin build-wallet-ui build-admin-ui build-web-ui
    @$root = (Get-Location).Path; \
     $bin = ("{{bin}}" -replace '/', '\'); \
     $tmp = Join-Path $env:TEMP 'XFChess-dev'; \
     New-Item -ItemType Directory -Force -Path $tmp | Out-Null; \
     $env_live = "Remove-Item Env:SOLANA_RPC_URL, Env:HELIUS_API_KEY -ErrorAction SilentlyContinue; `$env:SIGNING_SERVICE_URL='{{devnet_server}}'; `$env:BACKEND_URL='{{devnet_server}}'; `$env:RUST_LOG='{{RUST_LOG}}'; `$env:XFCHESS_WEB_URL='http://localhost:5173'"; \
     Set-Content -Path "$tmp\dev3-wallet-p1.ps1" -Value "Set-Location '$root\apps\tauri\wallet-ui'; npm run dev" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-tauri-p1.ps1"  -Value "$env_live; `$env:XFCHESS_OPEN_ADMIN='1'; Set-Location '$root'; & '$root\$bin\xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-game-p1.ps1"   -Value "$env_live; `$env:XFCHESS_NODE_KEY_PATH='$tmp\node_key_p1'; Set-Location '$root'; & '$root\$bin\xfchess.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-web.ps1"        -Value "`$env:XFCHESS_DEV_BACKEND='{{devnet_server}}'; Set-Location '$root\apps\website'; npm run dev" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-wallet-p2.ps1" -Value "`$env:VITE_BRIDGE_PORT='7474'; Set-Location '$root\apps\tauri\wallet-ui'; npx vite --port 5175" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-tauri-p2.ps1"  -Value "$env_live; `$env:XFCHESS_WALLET_PORT='7474'; `$env:XFCHESS_WALLET_URL='http://localhost:5175'; Set-Location '$root'; & '$root\$bin\xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-game-p2.ps1"   -Value "$env_live; `$env:XFCHESS_WALLET_PORT='7474'; `$env:XFCHESS_NODE_KEY_PATH='$tmp\node_key_p2'; Set-Location '$root'; & '$root\$bin\xfchess.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-tauri-p3.ps1"  -Value "$env_live; `$env:XFCHESS_WALLET_PORT='7494'; Set-Location '$root'; & '$root\$bin\xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev3-game-p3.ps1"   -Value "$env_live; `$env:XFCHESS_WALLET_PORT='7494'; `$env:XFCHESS_NODE_KEY_PATH='$tmp\node_key_p3'; Set-Location '$root'; & '$root\$bin\xfchess.exe'" -Encoding utf8; \
     $wt = (Get-Command wt -ErrorAction SilentlyContinue).Source; \
     if (-not $wt) { $cand = "$env:LOCALAPPDATA\Microsoft\WindowsApps\wt.exe"; if (Test-Path $cand) { $wt = $cand } }; \
     if ($wt) { \
         Write-Host "[ P1 ] Opening Player 1 window..." -ForegroundColor Cyan; \
         cmd /c "`"$wt`" -w new nt --title `"Wallet UI`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-wallet-p1.ps1`" ; nt --title Tauri -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-tauri-p1.ps1`" ; nt --title Game -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-game-p1.ps1`" ; nt --title `"Web Frontend`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-web.ps1`""; \
         Start-Sleep -Seconds 2; \
         Write-Host "[ P2 ] Opening Player 2 window..." -ForegroundColor Yellow; \
         cmd /c "`"$wt`" -w new nt --title `"Wallet UI`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-wallet-p2.ps1`" ; nt --title Tauri -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-tauri-p2.ps1`" ; nt --title Game -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-game-p2.ps1`""; \
         Start-Sleep -Seconds 2; \
         Write-Host "[ P3 ] Opening Player 3 window..." -ForegroundColor Magenta; \
         cmd /c "`"$wt`" -w new nt --title Tauri -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-tauri-p3.ps1`" ; nt --title Game -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev3-game-p3.ps1`"" \
     } else { \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-wallet-p1.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-tauri-p1.ps1'" -WindowStyle Minimized; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-game-p1.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-web.ps1'" -WindowStyle Normal; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-wallet-p2.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-tauri-p2.ps1'" -WindowStyle Minimized; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-game-p2.ps1'" -WindowStyle Normal; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-tauri-p3.ps1'" -WindowStyle Minimized; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev3-game-p3.ps1'" -WindowStyle Normal \
     }
    @Write-Host "  Server: {{devnet_server}} (devnet, play money)" -ForegroundColor White
    @Write-Host "  [P1] Wallet UI :5174  Bridge :7454  (window: XFChess P1)" -ForegroundColor Cyan
    @Write-Host "  [P2] Wallet UI :5175  Bridge :7474  (window: XFChess P2)" -ForegroundColor Yellow
    @Write-Host "  [P3] Wallet UI :7494/wallet-ui (built)  Bridge :7494  (window: XFChess P3)" -ForegroundColor Magenta
    @Write-Host "  Web Frontend: http://localhost:5173 (its /api goes to the server)" -ForegroundColor White
    @Write-Host "  Tournament Admin: opens from P1; sign in to LIVE SERVER with your admin account" -ForegroundColor Green
    @Write-Host "  3-player event: Swiss, capacity 4, start at 3, 3 rounds (each player sits out once)" -ForegroundColor Green

# The same stack with a server on this PC, for server work: dev-local launches the game,
# wallet app and website against it; dev2-local launches two players and the admin panel
# (LOCAL appears at sign-in while this server runs).
dev-local: kill build build-wallet-ui build-web-ui
    @Write-Host "" -ForegroundColor White
    @Write-Host "========================================" -ForegroundColor Cyan
    @Write-Host " XFChess Dev (server on this PC)" -ForegroundColor Cyan
    @Write-Host "========================================" -ForegroundColor Cyan
    @$wt = (Get-Command wt -ErrorAction SilentlyContinue).Source; \
     if (-not $wt) { $cand = "$env:LOCALAPPDATA\Microsoft\WindowsApps\wt.exe"; if (Test-Path $cand) { $wt = $cand } }; \
     $bin = "{{bin}}"; \
     $root = (Get-Location).Path; \
     $tmp = Join-Path $env:TEMP 'XFChess-dev'; \
     New-Item -ItemType Directory -Force -Path $tmp | Out-Null; \
     $env_common = "`$env:SIGNING_SERVICE_URL='{{local_server}}'; `$env:BACKEND_URL='{{local_server}}'; `$env:RUST_LOG='{{RUST_LOG}}'; `$env:HELIUS_API_KEY='{{HELIUS_API_KEY}}'; `$env:SOLANA_RPC_URL='{{SOLANA_RPC_URL}}'; `$env:ER_RPC_URL='{{ER_RPC_URL}}'; `$env:PROGRAM_ID='{{PROGRAM_ID}}'; `$env:XFCHESS_WEB_URL='http://localhost:5173'"; \
     Set-Content -Path "$tmp\dev-tauri.ps1" -Value "$env_common; Set-Location '$root'; & '$root/$bin/xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev-game.ps1"  -Value "$env_common; Set-Location '$root'; & '$root/$bin/xfchess.exe'" -Encoding utf8; \
     if ($wt) { \
         Write-Host "[LAUNCH] Using Windows Terminal tabs" -ForegroundColor Green; \
         & $wt -w 0 nt --title "Backend" -d "$root/services/backend" powershell -NoProfile -NoExit -Command "& '$root/$bin/signing-server.exe'"; \
         Start-Sleep -Seconds 2; \
         & $wt -w 0 nt --title "Wallet UI" -d "$root/apps/tauri/wallet-ui" powershell -NoProfile -NoExit -Command "npm run dev"; \
         Start-Sleep -Seconds 1; \
         & $wt -w 0 nt --title "Tauri" -d "$root" powershell -NoProfile -NoExit -File "$tmp\dev-tauri.ps1"; \
         Start-Sleep -Seconds 1; \
         & $wt -w 0 nt --title "Game" -d "$root" powershell -NoProfile -NoExit -File "$tmp\dev-game.ps1"; \
         & $wt -w 0 nt --title "Web Frontend" -d "$root/apps/website" powershell -NoProfile -NoExit -Command "`$env:XFCHESS_DEV_BACKEND='{{local_server}}'; npm run dev" \
     } else { \
         Write-Host "[LAUNCH] Windows Terminal not found, using separate windows" -ForegroundColor Yellow; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -Command Set-Location '$root/services/backend'; & '$root/$bin/signing-server.exe'" -WindowStyle Normal; \
         Start-Sleep -Seconds 2; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -Command Set-Location '$root/apps/tauri/wallet-ui'; npm run dev" -WindowStyle Normal; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev-tauri.ps1'" -WindowStyle Minimized; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev-game.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -Command `$env:XFCHESS_DEV_BACKEND='{{local_server}}'; Set-Location '$root/apps/website'; npm run dev" -WindowStyle Normal \
     }
    @Write-Host ""
    @Write-Host "Backend:          http://127.0.0.1:8090" -ForegroundColor White
    @Write-Host "Wallet UI (dev):  http://localhost:5174" -ForegroundColor White
    @Write-Host "Wallet Bridge:    http://localhost:7454" -ForegroundColor White
    @Write-Host "Web Frontend:     http://localhost:5173" -ForegroundColor White
    @Write-Host "Program ID:       {{PROGRAM_ID}}" -ForegroundColor White
    @Write-Host "========================================" -ForegroundColor Cyan

# Two players and the admin panel against a server on this PC.
dev2-local: kill build build-tauri-admin build-wallet-ui build-admin-ui build-web-ui
    @$root = (Get-Location).Path; \
     $bin = ("{{bin}}" -replace '/', '\'); \
     $tmp = Join-Path $env:TEMP 'XFChess-dev'; \
     New-Item -ItemType Directory -Force -Path $tmp | Out-Null; \
     $env_common = "`$env:SIGNING_SERVICE_URL='{{local_server}}'; `$env:BACKEND_URL='{{local_server}}'; `$env:RUST_LOG='{{RUST_LOG}}'; `$env:HELIUS_API_KEY='{{HELIUS_API_KEY}}'; `$env:SOLANA_RPC_URL='{{SOLANA_RPC_URL}}'; `$env:ER_RPC_URL='{{ER_RPC_URL}}'; `$env:PROGRAM_ID='{{PROGRAM_ID}}'; `$env:XFCHESS_WEB_URL='http://localhost:5173'"; \
     Set-Content -Path "$tmp\dev2-backend.ps1"   -Value "Set-Location '$root\services\backend'; `$env:JWT_SECRET='{{JWT_SECRET}}'; `$env:SIGNING_SERVICE_URL='{{local_server}}'; `$env:IDENTITY_ENCRYPTION_KEY='{{IDENTITY_ENCRYPTION_KEY}}'; `$env:IDENTITY_SALT='{{IDENTITY_SALT}}'; `$env:SOLANA_RPC_URL='{{SOLANA_RPC_URL}}'; `$env:ER_RPC_URL='{{ER_RPC_URL}}'; `$env:PROGRAM_ID='{{PROGRAM_ID}}'; `$env:FEE_PAYER_KEYS='{{FEE_PAYER_KEYS}}'; `$env:VPS_AUTHORITY_KEY='{{VPS_AUTHORITY_KEY}}'; `$env:KYC_AUTHORITY_KEY='{{KYC_AUTHORITY_KEY}}'; `$env:TOURNAMENT_FEE_RECIPIENT='{{TOURNAMENT_FEE_RECIPIENT}}'; `$env:RUST_LOG='{{RUST_LOG}}'; & '$root\$bin\signing-server.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-wallet-p1.ps1" -Value "Set-Location '$root\apps\tauri\wallet-ui'; npm run dev" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-tauri-p1.ps1"  -Value "$env_common; `$env:XFCHESS_OPEN_ADMIN='1'; Set-Location '$root'; & '$root\$bin\xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-game-p1.ps1"   -Value "$env_common; `$env:XFCHESS_NODE_KEY_PATH='$tmp\node_key_p1'; Set-Location '$root'; & '$root\$bin\xfchess.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-web.ps1"        -Value "`$env:XFCHESS_DEV_BACKEND='{{local_server}}'; Set-Location '$root\apps\website'; npm run dev" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-wallet-p2.ps1" -Value "`$env:VITE_BRIDGE_PORT='7474'; Set-Location '$root\apps\tauri\wallet-ui'; npx vite --port 5175" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-tauri-p2.ps1"  -Value "$env_common; `$env:XFCHESS_WALLET_PORT='7474'; `$env:XFCHESS_WALLET_URL='http://localhost:5175'; Set-Location '$root'; & '$root\$bin\xfchess-tauri.exe'" -Encoding utf8; \
     Set-Content -Path "$tmp\dev2-game-p2.ps1"   -Value "$env_common; `$env:XFCHESS_WALLET_PORT='7474'; `$env:XFCHESS_NODE_KEY_PATH='$tmp\node_key_p2'; Set-Location '$root'; & '$root\$bin\xfchess.exe'" -Encoding utf8; \
     $wt = (Get-Command wt -ErrorAction SilentlyContinue).Source; \
     if (-not $wt) { $cand = "$env:LOCALAPPDATA\Microsoft\WindowsApps\wt.exe"; if (Test-Path $cand) { $wt = $cand } }; \
     if ($wt) { \
         Write-Host "[ P1 ] Opening Player 1 window..." -ForegroundColor Cyan; \
         cmd /c "`"$wt`" -w new nt --title Backend -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-backend.ps1`" ; nt --title `"Wallet UI`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-wallet-p1.ps1`" ; nt --title Tauri -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-tauri-p1.ps1`" ; nt --title Game -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-game-p1.ps1`" ; nt --title `"Web Frontend`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-web.ps1`""; \
         Start-Sleep -Seconds 2; \
         Write-Host "[ P2 ] Opening Player 2 window..." -ForegroundColor Yellow; \
         cmd /c "`"$wt`" -w new nt --title `"Wallet UI`" -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-wallet-p2.ps1`" ; nt --title Tauri -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-tauri-p2.ps1`" ; nt --title Game -d `"$root`" powershell -NoProfile -NoExit -File `"$tmp\dev2-game-p2.ps1`"" \
     } else { \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-backend.ps1'" -WindowStyle Normal; \
         Start-Sleep -Seconds 2; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-wallet-p1.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-tauri-p1.ps1'" -WindowStyle Minimized; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-game-p1.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-web.ps1'" -WindowStyle Normal; \
         Start-Sleep -Seconds 1; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-wallet-p2.ps1'" -WindowStyle Normal; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-tauri-p2.ps1'" -WindowStyle Minimized; \
         Start-Process powershell -ArgumentList "-NoProfile -NoExit -File '$tmp\dev2-game-p2.ps1'" -WindowStyle Normal \
     }
    @Write-Host "  [P1] Backend :8090  Wallet UI :5174  Bridge :7454  (window: XFChess P1)" -ForegroundColor Cyan
    @Write-Host "  [P2] Wallet UI :5175  Bridge :7474  (window: XFChess P2)" -ForegroundColor Yellow
    @Write-Host "  Web Frontend: http://localhost:5173" -ForegroundColor White
    @Write-Host "  Tournament Admin: opens from P1; sign in on LOCAL with an ADMIN_USERS account (just admin-password <name>)" -ForegroundColor Green


# Build Solana program without Anchor IDL generation (works on Windows).
# SBPF v3: since Agave 4.x, devnet refuses new v0-v2 deployments. LTO is off because
# thin LTO links some bitcode-only crates as v0 objects, which a v3 link rejects.
build-program:
    $env:CARGO_PROFILE_RELEASE_LTO = 'off'; cargo build-sbf --arch v3 --manifest-path programs/xfchess-game-sbf/Cargo.toml

# Build program and IDL in the Linux Anchor toolchain container
build-program-docker:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/anchor.ps1

# Build and deploy using the Linux Anchor toolchain and local Solana config
deploy-program-docker:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/anchor.ps1 -Deploy

# Deploy to devnet
deploy-devnet:
    anchor deploy

# Compare local program bytes with devnet (read-only)
verify-program *args:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify/verify_devnet_program.ps1 {{args}}


# Start local Prometheus + Grafana monitoring stack
monitoring:
    docker compose -f infra/ops/monitoring/docker-compose.local.yml up -d
    @Write-Host "Grafana: http://localhost:3000" -ForegroundColor Green

# Stop monitoring stack
monitoring-down:
    docker compose -f infra/ops/monitoring/docker-compose.local.yml down


# Fast type-check all workspace crates (no codegen — much faster than build)
check:
    cargo check --workspace --features solana

# Fast type-check backend only
check-backend:
    cargo check -p backend

# Download the CC0 Lichess puzzle dump and upsert it into the local store DB
# (services/backend/data/db/sessions.db). Admin curation survives re-imports.
puzzles-refresh min_rating="600" max_dev="90":
    Invoke-WebRequest https://database.lichess.org/lichess_db_puzzle.csv.zst -OutFile target/lichess_db_puzzle.csv.zst
    cargo build -p backend --bin import_puzzles --release
    Set-Location services/backend; ../../target/release/import_puzzles.exe ../../target/lichess_db_puzzle.csv.zst --min-rating {{min_rating}} --max-dev {{max_dev}}

# Run all workspace tests
test:
    cargo test

# Run backend tests only
test-backend:
    cargo test -p backend

# Backend end-to-end API tests (self-contained — spawns its own in-process server)
test-e2e:
    cargo test -p backend --test e2e_api

# Live RPC smoke tests (Tier T2) — hits whatever SOLANA_RPC_URL is actually set
# to (Triton One in prod/staging). Needs a real RPC URL exported first; each
# test skips itself harmlessly if unset. See services/backend/tests/e2e_rpc_live.rs.
test-rpc-live:
    cargo test -p backend --test e2e_rpc_live -- --ignored --nocapture

# Run Solana program tests
test-program:
    cargo test -p xfchess-game

# Format + clippy
lint:
    cargo fmt
    cargo clippy --workspace


# Wipe local SQLite databases (sessions + vault) for a clean dev state
db-reset:
    @Write-Host "[DB] Resetting local databases..." -ForegroundColor Yellow
    @Stop-Process -Name "signing-server" -Force -ErrorAction SilentlyContinue
    @Start-Sleep -Milliseconds 300
    @Remove-Item -Force services/backend/data/db/sessions.db -ErrorAction SilentlyContinue
    @Remove-Item -Force services/backend/data/db/vault.db -ErrorAction SilentlyContinue
    @Remove-Item -Force services/backend/data/db/sessions.db-shm -ErrorAction SilentlyContinue
    @Remove-Item -Force services/backend/data/db/sessions.db-wal -ErrorAction SilentlyContinue
    @Remove-Item -Force services/backend/data/db/vault.db-shm -ErrorAction SilentlyContinue
    @Remove-Item -Force services/backend/data/db/vault.db-wal -ErrorAction SilentlyContinue
    @Write-Host "[DB] Done — databases will be recreated with migrations on next backend start" -ForegroundColor Green


# Auto-rebuild + restart backend on file changes (requires: cargo install cargo-watch)
watch-backend:
    @Write-Host "[WATCH] Watching backend for changes (cargo-watch)..." -ForegroundColor Cyan
    @Write-Host "        Install if missing: cargo install cargo-watch" -ForegroundColor DarkGray
    cargo watch -w services/backend/src -w crates -x "build -p backend --bin signing-server"


# Open the devnet server's health, the local website and Grafana (tournament admin is a desktop window: 'just admin')
open:
    @Start-Process "{{devnet_server}}/health"
    @Start-Process "http://localhost:5173"
    @Start-Process "http://localhost:3000"
    @Write-Host "Opened: backend health, web frontend, Grafana (tournament admin: 'just admin')" -ForegroundColor Green

# Check what is holding port 8090
port-check:
    @$conns = netstat -aon 2>$null | Select-String ":8090"; \
     if ($conns) { $conns | ForEach-Object { $_.Line } } \
     else { Write-Host "Port 8090 is free" -ForegroundColor Green }

# Tail the backend log (if redirected to file)
logs:
    @if (Test-Path "services/backend/backend.log") { Get-Content services/backend/backend.log -Wait -Tail 50 } \
     else { Write-Host "No backend.log found — logs go to the terminal window" }

# Tail wallet signing diagnostics
wallet-logs *args:
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/dev/tail_wallet_signing.ps1 {{args}}

# Launch eight isolated tournament participants; start 'just dev-local' first (it needs a server on this PC)
dev8:
    cmd /c scripts\dev\dev8.bat

# Exercise tournament RPC load (requires PowerShell 7; signs in with ADMIN_USERNAME / ADMIN_PASSWORD)
test-triton *args:
    pwsh -NoProfile -File scripts/verify/test_triton_load.ps1 {{args}}

# Clean all build artifacts
clean:
    cargo clean
    @if (Test-Path "apps/website/dist") { Remove-Item -Recurse -Force apps/website/dist }
    @if (Test-Path "apps/tauri/wallet-ui/dist") { Remove-Item -Recurse -Force apps/tauri/wallet-ui/dist }
    @if (Test-Path "apps/tauri/tournament-admin/dist") { Remove-Item -Recurse -Force apps/tauri/tournament-admin/dist }
