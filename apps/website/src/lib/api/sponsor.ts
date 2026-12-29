/** A sponsored USDC tournament prize: its state, and the sponsor's funding transaction. */

import { request } from './client';

/** `usdc_prize` on GET /api/tournament/{id}; absent for a tournament without a prize. */
export interface UsdcPrize {
  mint: string;
  sponsor: string | null;
  /** The planned prize, as a decimal USDC amount. */
  amount: string;
  funded: boolean;
  /** What the escrow holds, as a decimal USDC amount. */
  funded_amount: string;
  fund_action: string;
}

export interface SponsoredTournament {
  tournament_id: number;
  name: string;
  status: string;
  usdc_prize?: UsdcPrize | null;
}

export function getSponsoredTournament(id: number): Promise<SponsoredTournament> {
  return request(`/api/tournament/${id}`, { method: 'GET' });
}

/** The unsigned transfer the sponsor's wallet signs, base64-encoded. */
export function buildFundPrizeTransaction(
  id: number,
  account: string,
): Promise<{ transaction: string }> {
  return request(`/api/actions/tournament/${id}/fund-prize`, {
    method: 'POST',
    body: JSON.stringify({ account }),
  });
}

/** Decodes the base64 transaction the backend returns. */
export function decodeTransaction(base64: string): Uint8Array {
  return Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
}

/** Shortens a wallet address for display: "C1vn…gkw". */
export function shortAddress(address: string): string {
  return address.length > 10 ? `${address.slice(0, 4)}…${address.slice(-4)}` : address;
}
