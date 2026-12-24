// Checks both sides of the HTTP API:
//  1. every path the game, the desktop shell, the admin panel and the website call exists on the
//     server with that method;
//  2. every server route has a caller, or a reason in manifests/routes-without-caller.json.
// It reads source text, so a URL assembled from parts it cannot see is not checked. Where the
// method is not visible next to the path, only the path is checked.
// Usage: node scripts/coverage/callers.mjs [--list]
import fs from 'node:fs';
import path from 'node:path';
import { root, readJson, filesUnder } from './lib.mjs';

const BRIDGED = ['apps/tauri/wallet-ui/src', 'crates/xfchess-client-bevy/src', 'apps/tauri/src'];
const CALLERS = [
  ['crates/xfchess-client-bevy/src', '.rs'],
  ['crates/xfchess-client-network/src', '.rs'],
  ['crates/xfchess-client-solana/src', '.rs'],
  ['apps/xfchess-client/src', '.rs'],
  ['apps/tauri/src', '.rs'],
  ['apps/tauri/wallet-ui/src', '.ts'],
  ['apps/tauri/wallet-ui/src', '.tsx'],
  ['apps/tauri/tournament-admin/src', '.ts'],
  ['apps/tauri/tournament-admin/src', '.tsx'],
  ['services/backend/src/bin', '.rs'],
  ['apps/website/src', '.ts'],
  ['apps/website/src', '.tsx'],
];

const SERVER = 'scripts/coverage/manifests/backend-routes.json';
/** The wallet window and the game also talk to the desktop shell's own small server. */
const BRIDGE = 'scripts/coverage/manifests/bridge-routes.json';
const PARAM = '\u0000';
const segments = (p) => p.split('/').filter(Boolean);

/** Blanks comments and Rust test modules, keeping offsets. */
export function withoutComments(source, isRust) {
  const strings = isRust ? /"(?:[^"\\]|\\.)*"/ : /"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`/;
  let out = source.replace(new RegExp(`${strings.source}|//[^\\n]*|/\\*[\\s\\S]*?\\*/`, 'g'), (m) =>
    /^\/[/*]/.test(m) ? m.replace(/[^\n]/g, ' ') : m,
  );
  if (isRust) out = out.replace(/#\[cfg\(test\)\]\s*mod\s+\w+\s*\{[\s\S]*?\n\}/g, (m) => m.replace(/[^\n]/g, ' '));
  return out;
}

/** The path of a URL literal, with every inserted value as one parameter; null if it is no path. */
export function pathOf(literal) {
  let text = literal
    .replace(/\$\{(?:[^{}]|\{[^{}]*\})*\}/g, PARAM)
    .replace(/\{[^{}]*\}/g, PARAM)
    .split(/[?#]/)[0]
    .replace(/^https:\/\/(?:www\.)?xfchess\.com(?=\/)/, '');
  // The server's address, or a prefix held in a variable.
  text = text.replace(/^\u0000(?=\/)/, '');
  // A value glued to the end of a segment is a query string.
  text = text.replace(/([^/\u0000])\u0000+$/, '$1');
  if (!/^\/[a-z0-9]/.test(text) || /\s/.test(text)) return null;
  return text.replace(/\/$/, '');
}

function methodOf(source, start, end, nextLiteral, isRust) {
  const before = source.slice(Math.max(0, start - 160), start);
  const direct = before.match(/\.(get|post|put|delete|patch)\(\s*(?:&\s*)?(?:format!\(\s*)?$/);
  if (direct) return direct[1].toUpperCase();
  // `helper(Method::POST, "/path")`, `post_json("/path")`, `fetchJson("/path")`.
  const named = before.match(/Method::(GET|POST|PUT|DELETE|PATCH),\s*(?:&\s*)?(?:format!\(\s*)?$/)
    ?? before.match(/\b(get|post|put|delete|patch)(?:_\w+)?(?:::<[^()]*>)?\(\s*(?:&\s*)?(?:format!\(\s*)?$/);
  if (named) return named[1].toUpperCase();
  const window = source.slice(end, Math.min(source.length, end + 700, nextLiteral));
  const functionEnd = isRust ? window.search(/\n(?:    )?\}\n/) : -1;
  const after = functionEnd < 0 ? window : window.slice(0, functionEnd);
  if (isRust) {
    const call = after.match(/\.(get|post|put|delete|patch)\(\s*(?:&\s*)?(?:\w*(?:url|uri|endpoint|path)\w*\b|format!)/);
    if (call) return call[1].toUpperCase();
    const reqwest = after.match(/Method::(GET|POST|PUT|DELETE|PATCH)/) ?? before.match(/Method::(GET|POST|PUT|DELETE|PATCH)[^;]*$/);
    return reqwest ? reqwest[1] : null;
  }
  const option = after.match(/^[^;]*?\bmethod:\s*["'](GET|POST|PUT|DELETE|PATCH)["']/);
  if (option) return option[1];
  // `fetch(url)` and the admin panel's `request(url)` are GET without a method option.
  return /(?:\bfetch|\brequest(?:<[\s\S]*>)?|\bgetJson)\(\s*$/.test(before) && /^\s*[,)]/.test(after) && !/^\s*,\s*[a-z]/i.test(after)
    ? 'GET'
    : null;
}

export function callsIn(source, isRust) {
  const text = withoutComments(source, isRust);
  const literals = [...text.matchAll(isRust ? /"((?:[^"\\\n]|\\.)*)"/g : /"((?:[^"\\\n]|\\.)*)"|'((?:[^'\\\n]|\\.)*)'|`((?:[^`\\]|\\.)*)`/g)];
  const calls = [];
  literals.forEach((match, i) => {
    const found = pathOf(match[1] ?? match[2] ?? match[3] ?? '');
    if (!found) return;
    if (/\.(?:route|nest)\(\s*$/.test(text.slice(0, match.index))) return; // a route definition
    const next = literals.slice(i + 1).find((m) => pathOf(m[1] ?? m[2] ?? m[3] ?? ''))?.index ?? Infinity;
    calls.push({
      path: found,
      method: methodOf(text, match.index, match.index + match[0].length, next, isRust),
      line: text.slice(0, match.index).split('\n').length,
    });
  });
  return calls;
}

export function matches(route, called) {
  const a = segments(route);
  const b = segments(called);
  if (a.length !== b.length) return false;
  return a.every((part, i) => (part.startsWith('{') ? true : b[i] === part || b[i] === PARAM));
}

export function check(routes, calls, reasons, bridge = []) {
  const roots = new Set(routes.map((r) => segments(r.path)[0]));
  const used = new Set();
  const errors = [];
  for (const call of calls) {
    const parts = segments(call.path);
    if (parts.length === 1 && parts[0] === 'api') continue; // a prefix, not a route
    if (!roots.has(parts[0])) continue;
    if (BRIDGED.some((dir) => call.file.startsWith(dir)) && bridge.some((r) => matches(r.path, call.path) && (!call.method || r.method === call.method))) {
      // The shell passes these on to the server under the same path.
      routes.filter((r) => matches(r.path, call.path) && r.method === (call.method ?? r.method)).forEach((r) => used.add(`${r.method} ${r.path}`));
      continue;
    }
    const samePath = routes.filter((r) => matches(r.path, call.path));
    // A path with only parameters after its root would claim any route of that shape.
    const exact = samePath.filter((r) => segments(r.path).some((part, i) => i > 0 && part === segments(call.path)[i]));
    const candidates = exact.length ? exact : samePath;
    const hits = candidates.filter((r) => !call.method || r.method === call.method || r.method === 'ANY');
    const shown = call.path.replaceAll(PARAM, '{}');
    if (!samePath.length) errors.push(`${call.file}:${call.line} calls ${shown}, which the server does not have`);
    else if (!hits.length) errors.push(`${call.file}:${call.line} calls ${call.method} ${shown}; the server only has ${samePath.map((r) => r.method).join(', ')}`);
    hits.forEach((r) => used.add(`${r.method} ${r.path}`));
  }
  const known = new Set(routes.map((r) => `${r.method} ${r.path}`));
  for (const id of known) {
    if (!used.has(id) && !reasons[id]) errors.push(`${id} has no caller; use it, delete it, or give the reason in scripts/coverage/manifests/routes-without-caller.json`);
  }
  for (const id of Object.keys(reasons)) {
    if (!known.has(id)) errors.push(`${id} is listed without a caller but no longer exists`);
    else if (used.has(id)) errors.push(`${id} is listed without a caller but has one now`);
  }
  return { errors, used };
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.join(root, 'scripts', 'coverage', 'callers.mjs')) {
  const calls = CALLERS.flatMap(([dir, extension]) =>
    filesUnder(dir, extension)
      .filter((file) => !/\.test\.tsx?$/.test(file) && !/(^|\/)tests?(\.rs|\/)/.test(file))
      .flatMap((file) =>
        callsIn(fs.readFileSync(path.join(root, file), 'utf8'), extension === '.rs').map((call) => ({ ...call, file })),
      ),
  );
  const { errors, used } = check(
    readJson(SERVER),
    calls,
    readJson('scripts/coverage/manifests/routes-without-caller.json'),
    readJson(BRIDGE),
  );
  if (process.argv.includes('--list')) calls.forEach((c) => console.log(`${c.method ?? '?'} ${c.path.replaceAll(PARAM, '{}')}  ${c.file}:${c.line}`));
  if (errors.length) {
    console.error(errors.join('\n'));
    process.exit(1);
  }
  console.log(`${used.size} routes have a caller; the rest have a reason.`);
}
