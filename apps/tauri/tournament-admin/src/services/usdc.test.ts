import { expect, it } from "vitest";
import { fmtUsdc, isUsdcAmount, parseUsdc } from "./usdc";

it("shows two decimals and never rounds up", () => {
  expect(fmtUsdc(0)).toBe("0.00 USDC");
  expect(fmtUsdc(5_000_000)).toBe("5.00 USDC");
  expect(fmtUsdc(1_999_999)).toBe("1.99 USDC");
  expect(fmtUsdc(250_000)).toBe("0.25 USDC");
});

it("reads typed amounts exactly", () => {
  expect(parseUsdc("5")).toBe(5_000_000);
  expect(parseUsdc(" 2.5 ")).toBe(2_500_000);
  expect(parseUsdc("0.29")).toBe(290_000);
  for (const bad of ["", "-1", "1e3", "abc", "1,000", "1.001", "99999999999999"]) expect(parseUsdc(bad)).toBeNull();
});

it("wants more than zero for a prize or a refund", () => {
  for (const ok of ["500", "12.5", "0.01", " 1 "]) expect(isUsdcAmount(ok)).toBe(true);
  for (const bad of ["", "0", "0.00", "0.001", "-1"]) expect(isUsdcAmount(bad)).toBe(false);
});
