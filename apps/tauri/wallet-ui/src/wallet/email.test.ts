import { afterEach, expect, it, vi } from "vitest";
import { fetchAccountEmail, isValidEmail, normaliseEmail, saveAccountEmail } from "./email";

const response = (value: unknown, status = 200) => ({ ok: status < 400, status,
  headers: { get: () => "application/json" }, json: async () => value, text: async () => JSON.stringify(value) });
afterEach(() => vi.unstubAllGlobals());

it("accepts ordinary addresses and rejects obvious typos", () => {
  expect(isValidEmail("player@example.com")).toBe(true);
  expect(isValidEmail("  Player+tag@Example.co.uk ")).toBe(true);
  for (const bad of ["", "player", "player@example", "a@@b.com", "@example.com", "pla yer@example.com"]) {
    expect(isValidEmail(bad)).toBe(false);
  }
});

it("sends the trimmed, lower-cased address through the bridge with the JWT", async () => {
  const fetchMock = vi.fn().mockResolvedValue(response({ ok: true }));
  vi.stubGlobal("fetch", fetchMock);
  await saveAccountEmail("test-jwt", "  Player@Example.COM ");
  const [url, init] = fetchMock.mock.calls[0];
  expect(new URL(url).pathname).toBe("/api/auth/add-email");
  expect(JSON.parse(init.body)).toEqual({ email: "player@example.com" });
  expect(init.headers.Authorization).toBe("Bearer test-jwt");
  expect(normaliseEmail(" A@B.CO ")).toBe("a@b.co");
});

it("says the address belongs to another account when it is taken", async () => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ...response({}, 409), text: async () => "Email already in use" }));
  await expect(saveAccountEmail("test-jwt", "taken@example.com")).rejects.toThrow("already on another XFChess account");
});

it("treats a missing or blank email on /me as none on file", async () => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue(response({ username: "Tester", email: null })));
  expect(await fetchAccountEmail("test-jwt")).toBeNull();
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue(response({ username: "Tester", email: " " })));
  expect(await fetchAccountEmail("test-jwt")).toBeNull();
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue(response({ username: "Tester", email: "player@example.com" })));
  expect(await fetchAccountEmail("test-jwt")).toBe("player@example.com");
});
