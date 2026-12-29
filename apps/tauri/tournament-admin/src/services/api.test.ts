import { afterEach, expect, it, vi } from "vitest";
const { fetchMock } = vi.hoisted(() => ({ fetchMock: vi.fn() }));
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: fetchMock }));
import { apiClient, blinkUrl, sponsorPageUrl } from "./api";
afterEach(() => { apiClient.clearCredentials(); fetchMock.mockReset(); vi.useRealTimers(); });

it("rejects unsafe monetary values before making a request", async () => {
  const send = (body: unknown) => (apiClient as unknown as { request(p: string, o: RequestInit): Promise<{ error?: { code?: string } }> })
    .request("/x", { method: "POST", body: JSON.stringify(body) });
  for (const amount of [Number.NaN, Infinity, -1, 0.5, Number.MAX_SAFE_INTEGER + 1]) {
    expect((await send({ prize_units: amount })).error?.code).toBe("INVALID_AMOUNT");
  }
  expect(fetchMock).not.toHaveBeenCalled();
});

it("sends the admin session in X-Admin-Session and nothing once signed out", async () => {
  fetchMock.mockImplementation(async () => new Response("{}", { headers: { "content-type": "application/json" } }));
  apiClient.setCredentials("session-token", "http://127.0.0.1:8090");
  await apiClient.getAuditLog(1);
  const headers = fetchMock.mock.lastCall?.[1].headers;
  expect(headers.get("X-Admin-Session")).toBe("session-token");
  expect(headers.get("X-API-Key")).toBeNull();
  apiClient.clearCredentials();
  await apiClient.getAuditLog(1);
  expect(fetchMock.mock.lastCall?.[1].headers.get("X-Admin-Session")).toBeNull();
});

it("rejects a response from a previous environment", async () => {
  let finish!: (response: Response) => void;
  fetchMock.mockImplementation(() => new Promise<Response>(resolve => { finish = resolve; }));
  apiClient.setCredentials("local-key", "http://127.0.0.1:8090");
  const pending = apiClient.getHealth();
  apiClient.setCredentials("production-key", "http://127.0.0.1:8091");
  finish(new Response(JSON.stringify({ status: "ok" }), { headers: { "content-type": "application/json" } }));
  expect((await pending).error?.code).toBe("STALE_RESPONSE");
  expect(fetchMock.mock.calls[0][0]).toBe("http://127.0.0.1:8090/health");
});

it("aborts stalled requests at the deadline", async () => {
  vi.useFakeTimers();
  fetchMock.mockImplementation((_url, options) => new Promise((_resolve, reject) => {
    options.signal.addEventListener("abort", () => reject(new Error("timeout")));
  }));
  const pending = apiClient.getHealth();
  await vi.advanceTimersByTimeAsync(30000);
  expect((await pending).ok).toBe(false);
  expect(fetchMock.mock.calls[0][1].signal.aborted).toBe(true);
});

it("links the sponsor to the website that sits beside the backend", () => {
  expect(sponsorPageUrl("https://xfchess.com", 7)).toBe("https://xfchess.com/sponsor/7");
  expect(sponsorPageUrl("http://127.0.0.1:8090", 7)).toBe("http://127.0.0.1:5173/sponsor/7");
  expect(sponsorPageUrl("not a url", 7)).toBe("https://xfchess.com/sponsor/7");
});

it("Blink links wrap the HTTPS action URL for dial.to", () => {
  expect(blinkUrl("https://xfchess.com", 7)).toBe(
    "https://dial.to/?action=solana-action%3Ahttps%3A%2F%2Fxfchess.com%2Fapi%2Factions%2Ftournament%2F7",
  );
  expect(decodeURIComponent(blinkUrl("http://example.test:8090", 7, "fund-prize"))).toBe(
    "https://dial.to/?action=solana-action:https://example.test:8090/api/actions/tournament/7/fund-prize",
  );
  expect(blinkUrl("not a url", 3)).toContain(encodeURIComponent("https://xfchess.com/api/actions/tournament/3"));
});
