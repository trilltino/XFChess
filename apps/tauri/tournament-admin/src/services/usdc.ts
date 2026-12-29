/** Money in the panel is USDC, held in units of one millionth and shown to the cent. */
export const UNITS_PER_USDC = 1_000_000;
const UNITS_PER_CENT = 10_000;

/** `5.00 USDC`. Part of a cent is dropped, so nobody is shown more than there is. */
export function fmtUsdc(units: number): string {
  const cents = Math.floor(units / UNITS_PER_CENT);
  return `${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, "0")} USDC`;
}

/** Reads a typed amount such as `5` or `2.50` as units; null when it is not a whole number of cents. */
export function parseUsdc(raw: string): number | null {
  const match = /^(\d+)(?:\.(\d{1,2}))?$/.exec(raw.trim());
  if (!match) return null;
  const units = (Number(match[1]) * 100 + Number((match[2] ?? "").padEnd(2, "0"))) * UNITS_PER_CENT;
  return Number.isSafeInteger(units) ? units : null;
}

/** A positive USDC amount in whole cents. */
export const isUsdcAmount = (raw: string): boolean => (parseUsdc(raw) ?? 0) > 0;
