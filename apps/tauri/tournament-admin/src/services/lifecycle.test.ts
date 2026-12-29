import { describe, expect, it } from "vitest";
import { nextStep, playersNeededToStart } from "./lifecycle";
import type { TournamentDetail } from "./tournamentDetail";

const base = (over: Partial<TournamentDetail> = {}): TournamentDetail => ({
  tournament_id: 1, name: "T", status: "Registration", max_players: 4, entry_fee_units: 0,
  players: [], prize_shares: [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0], format: "SingleElimination",
  ...over,
});

describe("nextStep", () => {
  it("waits for the sponsor before anything else", () => {
    const prize = { mint: "m", sponsor: "s", amount: "500.00", funded: false, funded_amount: "0", fund_action: "" };
    const full = base({ entry_fee_units: 5_000_000, players: ["a", "b", "c", "d"], usdc_prize: prize });
    expect(nextStep(full).title).toMatch("500.00 USDC");
    expect(nextStep(full).action).toBeUndefined();
    expect(nextStep({ ...full, usdc_prize: { ...prize, funded: true } }).action).toBe("start");
  });

  it("brackets wait until full, then offer start", () => {
    expect(nextStep(base({ players: ["a", "b", "c"] })).title).toMatch("3/4");
    expect(nextStep(base({ players: ["a", "b", "c"] })).action).toBeUndefined();
    expect(nextStep(base({ players: ["a", "b", "c", "d"] })).action).toBe("start");
  });

  it("Swiss starts at its minimum, not at capacity", () => {
    const swiss = base({ format: "Swiss", max_players: 16, min_players: 4, total_rounds: 5 });
    expect(playersNeededToStart(swiss)).toBe(4);
    expect(nextStep({ ...swiss, players: ["a", "b", "c"] }).action).toBeUndefined();
    expect(nextStep({ ...swiss, players: ["a", "b", "c", "d"] }).action).toBe("start");
  });

  it("active events run themselves; completed ones lead to payout", () => {
    expect(nextStep(base({ status: "Active" })).tone).toBe("waiting");
    expect(nextStep(base({ status: "Completed" })).action).toBeUndefined();
    expect(nextStep(base({ status: "Completed", results_under_review: true })).action).toBe("approve-release");
    expect(
      nextStep(base({ status: "Completed", results_under_review: true, prize_release_approved: true })).action,
    ).toBeUndefined();
    expect(nextStep(base({ status: "Completed", prizes_distributed: true })).tone).toBe("done");
    expect(nextStep(base({ status: "Cancelled" })).tone).toBe("done");
  });
});
