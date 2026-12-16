import { expect, it } from "vitest";
import { isUsdcAmount } from "./CreateTournament";

it("accepts USDC amounts with up to six decimals and nothing else", () => {
  for (const ok of ["500", "12.5", "0.000001", " 1 "]) expect(isUsdcAmount(ok)).toBe(true);
  for (const bad of ["", "0", "0.0", "1.0000001", "-1", "1e3", "abc", "1,000"]) expect(isUsdcAmount(bad)).toBe(false);
});
