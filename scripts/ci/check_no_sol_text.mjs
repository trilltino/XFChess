// Money shown to anyone is USDC. This fails when text in the apps, the website or a message
// from the server names SOL again. Comments and Rust test modules are not read.
// Usage: node scripts/ci/check_no_sol_text.mjs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { root, filesUnder } from '../coverage/lib.mjs';
import { withoutComments } from '../coverage/callers.mjs';

const PLACES = [
  'crates/xfchess-client-bevy/src',
  'crates/xfchess-client-network/src',
  'apps/xfchess-client/src',
  'apps/tauri/src',
  'apps/tauri/wallet-ui/src',
  'apps/tauri/tournament-admin/src',
  'apps/website/src',
  'services/backend/src/signing/blinks',
  'services/backend/src/signing/routes',
];

/** Where SOL may still be named, and why. */
const ALLOWED = {
  // The server's own wallets pay the network costs, and an admin has to top them up.
  'apps/tauri/tournament-admin/src/components/Dashboard.tsx': 'server wallet balance',
  'apps/tauri/tournament-admin/src/components/Settings.tsx': 'server wallet warning level',
  'apps/tauri/tournament-admin/src/components/tournaments/CreateTournament.tsx': 'server wallet balance',
  'services/backend/src/signing/routes/admin.rs': 'server wallet balance',
  'services/backend/src/signing/routes/debug.rs': 'server wallet balance',
  'apps/tauri/tournament-admin/src/components/TransactionDebugger.tsx': 'network cost of a transaction',
  // Puzzles are parked: no menu leads there.
  'apps/tauri/tournament-admin/src/components/Puzzles.tsx': 'parked',
  'crates/xfchess-client-bevy/src/puzzle/hub.rs': 'parked',
  'crates/xfchess-client-bevy/src/puzzle/hud.rs': 'parked',
  'services/backend/src/signing/routes/puzzle.rs': 'parked',
};

/** Read from Solana's own messages, never shown. */
const SOLANA_WORDS = 'insufficient lamports';
const NAMES_SOL = /(?<![\w/_-])(?:SOL|[Ll]amports)(?![\w_-])|◎/;

/** The lines of `source` whose text names SOL. */
export function linesNamingSol(source, isRust) {
  const text = withoutComments(source, isRust);
  const found = new Set();
  const lineAt = (offset) => text.slice(0, offset).split('\n').length;
  const strings = isRust
    ? /"(?:[^"\\]|\\[\s\S])*"/g
    : /"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`|>[^<>{}]+[<{]|\}[^<>{}]+</g;
  for (const match of text.matchAll(strings)) {
    const at = match[0].replaceAll(SOLANA_WORDS, ' '.repeat(SOLANA_WORDS.length)).search(NAMES_SOL);
    if (at >= 0) found.add(lineAt(match.index + at));
  }
  return [...found];
}

export function check() {
  const problems = Object.keys(ALLOWED)
    .filter((name) => !fs.existsSync(path.resolve(root, name)))
    .map((name) => `${name} is gone; take it off the list of exceptions`);
  for (const place of PLACES) {
    const files = ['.rs', '.ts', '.tsx'].flatMap((extension) => filesUnder(place, extension));
    if (files.length === 0) throw new Error(`${place} has no source files; correct the list of places`);
    for (const file of files) {
      const name = path.relative(root, path.resolve(root, file)).replaceAll('\\', '/');
      if (name in ALLOWED || /\.test\.tsx?$/.test(name)) continue;
      const source = fs.readFileSync(path.resolve(root, file), 'utf8');
      for (const line of linesNamingSol(source, name.endsWith('.rs'))) problems.push(`${name}:${line}`);
    }
  }
  return problems;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const problems = check();
  if (problems.length) {
    console.error(`SOL is named in text people see; show USDC instead:\n${problems.join('\n')}`);
    process.exit(1);
  }
  console.log('No text names SOL.');
}
