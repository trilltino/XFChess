import { test } from 'node:test';
import assert from 'node:assert/strict';
import { rustSummary } from './collect.mjs';
import { decreases } from './ratchet.mjs';
import { callsIn, check } from './callers.mjs';
import { check as checkNoSol, linesNamingSol } from '../ci/check_no_sol_text.mjs';

test('attributes files to the deepest package and excludes test/dependency sources', () => {
  const f = (filename, covered, count) => ({filename, summary: {lines: {covered, count}, branches: {covered: 0, count: 0}}});
  const result = rustSummary({data:[{files:[f('C:\\repo\\src\\lib.rs', 3, 10), f('C:\\repo\\libs\\rules\\src\\lib.rs', 8, 10), f('C:\\repo\\tests\\test.rs', 100, 100), f('C:\\registry\\src\\lib.rs', 100, 100)]}]}, [{name:'rules', dir:'C:/repo/libs/rules'}, {name:'app', dir:'C:/repo'}]);
  assert.equal(result.app.lines.percent, 30);
  assert.equal(result.rules.lines.percent, 80);
  assert.equal(result.app.branches.percent, null, 'unmeasured branches must not become 100%');
});

test('ratchet catches denominator growth and lost branch data without rounded-percent masking', () => {
  const row = (covered, total) => ({covered, total, percent: Number((covered*100/total).toFixed(2))});
  const baseline = {packages:{a:{state:'measured', lines:row(9000, 10000), branches:row(2,4)}}};
  assert.equal(decreases(baseline, {packages:{a:{state:'measured', lines:row(9000,10001)}}}).length, 2);
  assert.deepEqual(decreases(baseline, {packages:{a:{state:'measured', lines:row(99,100), branches:row(3,4)}}}), []);
});

test('a call is checked with its method, and comments, tests and other sites are left out', () => {
  const rust = callsIn(`
    // .get(format!("{}/gone", base))
    client.post(format!("{}/dispute/{}", vps_base(), id)).send();
    let url = format!("{}/games/{}/pgn?raw=1", base, id);
    client.get(&url).send();
    client.get("https://api.example.com/v3/price");
#[cfg(test)]
mod tests {
    fn t() { client.get("/only/in/tests"); }
}
fn after() { helper(Method::DELETE, "/friends/1"); }
`, true).map(({ path, method }) => [method, path.replaceAll('\u0000', '{}')]);
  assert.deepEqual(rust, [['POST', '/dispute/{}'], ['GET', '/games/{}/pgn'], ['DELETE', '/friends/1']]);
  const admin = callsIn('this.request<any>(`/admin/tournament/${encodeURIComponent(id)}/start`, { method: "POST" })', false);
  assert.equal(admin[0].method, 'POST');
});

test('a wrong method, a missing route, an unused route and a stale reason all fail', () => {
  const routes = [{ method: 'GET', path: '/dispute/{game_id}' }, { method: 'GET', path: '/games' }, { method: 'GET', path: '/metrics' }];
  const call = (method, path) => ({ method, path, file: 'a.rs', line: 1 });
  const { errors } = check(routes, [call('POST', '/dispute/submit'), call('GET', '/games/7/chat'), call('GET', '/metrics')], { 'GET /metrics': 'Monitoring.' });
  assert.equal(errors.length, 5, errors.join('\n'));
  assert.deepEqual(check(routes.slice(1), [call('GET', '/games')], { 'GET /metrics': 'Monitoring.' }).errors, []);
});

test('no text people see names SOL', () => {
  const rust = 'let a = "Pay 5 SOL"; // 5 SOL\nlet b = "Solana, https://x/sol";\nlet c = "10 lamports";';
  assert.deepEqual(linesNamingSol(rust, true), [1, 3]);
  const page = "const a = 'test SOL';\n<b>Win {n} SOL</b>\n<i>USDC on Solana</i>";
  assert.deepEqual(linesNamingSol(page, false), [1, 2]);
  assert.deepEqual(checkNoSol(), []);
});
