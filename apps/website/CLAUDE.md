# CLAUDE.md

Guidance for Claude Code when working in `apps/website`.

## What this is

The React 19 + TypeScript + Vite site served at xfchess.com: the marketing
pages, the download page, the tournament list and the USDC prize sponsor page.
It talks only to the backend API (`src/lib/api/`); the backend builds every
transaction.

| Route | Page | Notes |
|-------|------|-------|
| `/`, `/home` | `pages/marketing/home.tsx` | |
| `/features` | `pages/marketing/features.tsx` | |
| `/play` | `pages/play/play.tsx` | Download links |
| `/how-to-play` | `pages/how-to-play/how-to-play.tsx` | Install, controls and each way to play |
| `/tournaments` | `pages/tournaments/tournaments.tsx` | Only when built with `VITE_TOURNAMENTS=true` (`src/lib/features.ts`) |
| `/sponsor/:id` | `pages/sponsor/fund-prize.tsx` | Lazy-loaded; the only page with a wallet connection |

## Commands

```bash
npm ci
npm run dev        # Vite on :5173; /api is proxied to https://xfchess.com
npm run build      # tsc -b, vite build, then scripts/prerender.mjs → dist/
npm run lint       # ESLint
npm run test:e2e   # Playwright, tests/e2e/
npm run preview    # serve dist/
```

Set `XFCHESS_DEV_BACKEND=http://127.0.0.1:8090` to proxy `/api` to a backend on
this PC instead (`just web-stack` does this). There are no Vitest tests yet;
Playwright is the functional gate.

## Settings

| Variable | Effect |
|----------|--------|
| `VITE_BACKEND_URL` | API origin for production builds; empty means same origin |
| `VITE_SOLANA_CLUSTER` | Cluster the sponsor page tells wallets to use |
| `VITE_TOURNAMENTS` | `true` shows the tournaments page, nav link and card |

The deploy (`infra/ops/scripts/deploy.ps1`) builds the site from a clean
checkout and sets `VITE_BACKEND_URL` from its `-Domain`. Vite reads the others
from `apps/website/.env` and `.env.production`, which are not in git: a deploy
from a fresh worktree needs them copied in.

## Architecture notes

- **Transactions come from the backend.** The sponsor page asks the backend for
  a serialized transaction, decodes it with `@solana/web3.js` and sends it with
  the wallet adapter's `sendTransaction`. Do not build program instructions in
  the browser.
- **Wallet adapter is scoped to the sponsor page.** Nothing else connects a
  wallet; tournament sign-up happens in the game or through a Blink.
- **`public/.well-known/assetlinks.json`** ties the Android app to xfchess.com;
  wallets check it before trusting the app. It is written from the release
  signing certificate by `scripts/build/android-assetlinks.ps1` (never by hand),
  then committed, so a deploy from a clean checkout carries it. nginx has its own
  location for it, because it otherwise refuses dot paths.
- **`public/actions.json`** maps Blink URLs to `/api/actions/`. nginx serves it
  to every origin; keep it valid JSON.
- **`src/lib/xfchess_game.json`** is a copy of the program IDL. The site does
  not import it, but `programs/xfchess-game/tests/abi_snapshot_tests.rs` and
  `scripts/verify/count_program_accounts.py` read it, so regenerate it when
  program instructions or accounts change.
