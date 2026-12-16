import { describe, expect, it } from 'vitest';
import { serverLight } from './serverStatus';

const ticking = {
  settlement_worker: { status: 'ok' },
  tournament_scheduler: { status: 'ok' },
  prize_distributor: { status: 'ok' },
};

describe('serverLight', () => {
  it('is green only when connected, healthy and every job is ticking', () => {
    expect(serverLight({ reachable: true, healthy: true, workers: ticking }).color).toBe('green');
  });

  it('is red when the server does not answer or is unhealthy', () => {
    expect(serverLight({ reachable: false, healthy: false, workers: null })).toMatchObject({ color: 'red', label: 'Disconnected' });
    expect(serverLight({ reachable: true, healthy: false, workers: ticking }).color).toBe('red');
  });

  it('is yellow and names the job when one stops ticking', () => {
    const light = serverLight({ reachable: true, healthy: true, workers: { ...ticking, prize_distributor: { status: 'stale' } } });
    expect(light).toMatchObject({ color: 'yellow', label: 'Jobs stalled' });
    expect(light.detail).toContain('prize distributor');
  });

  it('is yellow while jobs have not run yet or cannot be read', () => {
    expect(serverLight({ reachable: true, healthy: true, workers: { ...ticking, tournament_scheduler: { status: 'not_yet_ticked' } } }).label).toBe('Starting');
    expect(serverLight({ reachable: true, healthy: true, workers: null }).color).toBe('yellow');
  });
});
