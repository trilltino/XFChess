import { API_BASE, SESSION_ID, apiPost } from "./bridge";

// Mirrors the backend's add-email check, so the form can reject obvious typos
// before a round trip. The backend stays the authority.
export function normaliseEmail(raw: string): string {
  return raw.trim().toLowerCase();
}

export function isValidEmail(raw: string): boolean {
  const email = normaliseEmail(raw);
  const parts = email.split("@");
  return email.length >= 3 && email.length <= 254 && !/\s/.test(email)
    && parts.length === 2 && parts[0].length > 0 && parts[1].includes(".");
}

// The account's email on file, or null when it has none.
export async function fetchAccountEmail(token: string): Promise<string | null> {
  const resp = await fetch(`${API_BASE}/api/auth/me`, {
    headers: { Authorization: `Bearer ${token}`, "X-Session-Id": SESSION_ID },
    signal: AbortSignal.timeout(15000),
  });
  if (!resp.ok) throw new Error(`auth/me failed: ${resp.status}`);
  const me: { email?: string | null } = await resp.json();
  return me.email?.trim() ? me.email : null;
}

// Goes through the bridge, which records the save so the game stops asking.
export async function saveAccountEmail(token: string, raw: string): Promise<void> {
  try {
    await apiPost("/api/auth/add-email", { email: normaliseEmail(raw) }, token);
  } catch (e: any) {
    // Each account needs its own address; the backend's wording says only that
    // the address is taken.
    if (/already in use/i.test(e?.message ?? "")) {
      throw new Error("That email is already on another XFChess account. Use a different address.");
    }
    throw e;
  }
}
