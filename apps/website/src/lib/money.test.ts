import { describe, expect, it } from 'vitest';
import { formatUsdc, lamportsToUsdc } from './money';

describe('USDC amounts', () => {
    it('reads to two decimal places', () => {
        expect(formatUsdc(12.345678)).toBe('12.35 USDC');
        expect(formatUsdc(500)).toBe('500.00 USDC');
        expect(formatUsdc(lamportsToUsdc(50_000_000, 100))).toBe('5.00 USDC');
        expect(formatUsdc(lamportsToUsdc(0, null))).toBe('0.00 USDC');
    });

    it('shows a dash without a price', () => {
        expect(formatUsdc(lamportsToUsdc(50_000_000, null))).toBe('— USDC');
        expect(formatUsdc(Number.NaN)).toBe('— USDC');
    });
});
