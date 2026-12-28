/**
 * Money as players read it: "12.34 USDC". Amounts the chain holds in lamports are
 * converted at Pyth's SOL/USD price, which the backend reads.
 */

import { request } from './api/client';

const LAMPORTS_PER_SOL = 1_000_000_000;

/** "12.34 USDC", or "— USDC" when the amount is not known. */
export function formatUsdc(amount: number | null): string {
    return amount === null || !Number.isFinite(amount) ? '— USDC' : `${amount.toFixed(2)} USDC`;
}

export function lamportsToUsdc(lamports: number, usdPerSol: number | null): number | null {
    if (lamports === 0) return 0;
    return usdPerSol === null ? null : (lamports / LAMPORTS_PER_SOL) * usdPerSol;
}

/** The price behind the contract's minimum stake; `null` when it cannot be read. */
export async function getUsdPerSol(): Promise<number | null> {
    try {
        const prices = await request<{ min_wager_usd_cents: number; min_wager_lamports: number }>(
            '/api/rates/platform-fee',
            { method: 'GET' },
        );
        const rate =
            prices.min_wager_usd_cents / 100 / (prices.min_wager_lamports / LAMPORTS_PER_SOL);
        return Number.isFinite(rate) && rate > 0 ? rate : null;
    } catch {
        return null;
    }
}
