/** Shared JSON client and backend URL resolution. */

/**
 * Where API calls go. Empty means this site's own origin: xfchess.com in production, and
 * in development the Vite dev server, which forwards /api to the devnet server (or to
 * XFCHESS_DEV_BACKEND; see vite.config.ts).
 */
export const BACKEND_URL: string =
  (import.meta.env.VITE_BACKEND_URL as string | undefined) ?? '';

/** The `message` of a JSON error body (the Blinks' `ActionError`), else the body itself. */
export function errorMessage(body: string): string {
  try {
    const parsed: unknown = JSON.parse(body);
    if (parsed && typeof parsed === 'object' && typeof (parsed as { message?: unknown }).message === 'string') {
      return (parsed as { message: string }).message;
    }
  } catch {
    // Not JSON: show it as sent.
  }
  return body;
}

/** Fetch JSON; throw the response body on non-2xx, or Request failed: <status> if unreadable. */
export async function request<T>(
  path: string,
  init: RequestInit = {},
): Promise<T> {
  const res = await fetch(`${BACKEND_URL}${path}`, {
    headers: { 'Content-Type': 'application/json', ...(init.headers || {}) },
    ...init,
  });
  if (!res.ok) {
    const text = await res.text().catch(() => '');
    throw new Error(errorMessage(text) || `Request failed: ${res.status}`);
  }
  return (await res.json()) as T;
}
