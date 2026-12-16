import { afterEach, expect, it, vi } from 'vitest';

const fetchMock = vi.fn();
vi.mock('@tauri-apps/plugin-http', () => ({ fetch: (...args: unknown[]) => fetchMock(...args) }));

import { localServerRunning } from './localServer';

afterEach(() => fetchMock.mockReset());

it('offers LOCAL only while a server on this PC answers its health check', async () => {
  fetchMock.mockResolvedValueOnce({ ok: true });
  await expect(localServerRunning()).resolves.toBe(true);
  expect(fetchMock.mock.calls[0][0]).toBe('http://127.0.0.1:8090/health');

  fetchMock.mockRejectedValueOnce(new Error('connection refused'));
  await expect(localServerRunning()).resolves.toBe(false);

  fetchMock.mockResolvedValueOnce({ ok: false });
  await expect(localServerRunning()).resolves.toBe(false);
});
