import { describe, expect, it } from "vitest";
import type { HeldPrizeEvent } from "./api";
import { canApprove, describeCheck, describeReason, describeWager, flaggedWallets, gamesToLookAt } from "./heldPrizes";

const event = (over: Partial<HeldPrizeEvent> = {}): HeldPrizeEvent => ({
  tournament_id: 1, name: "t", prize_pool: 1_000_000, usdc_prize_units: 0, large: false,
  completed_at: 1_000, held_since: 1_000, report_window_ends_at: null, approved: false, kept: false,
  release: false, reasons: [], games: [], ...over,
});

describe("held prizes", () => {
  it("describes every reason in plain words", () => {
    expect(describeReason({ reason: "unchecked", games: [1, 2] })).toBe("2 games have no result yet");
    expect(describeReason({ reason: "flagged", games: [1], wallets: ["a"] })).toBe("1 game was flagged (1 player)");
    expect(describeReason({ reason: "report_window", until: 7_200 }, 0)).toBe("Large event: player reports are open for 2 more hours");
    expect(describeReason({ reason: "kept_by_admin" })).toBe("You chose to keep holding");
  });

  it("says when a game was a no-show", () => {
    expect(describeCheck({ result: "too_short", plies: 0 })).toBe("no moves (no-show)");
    expect(describeCheck({ result: "too_short", plies: 4 })).toBe("ended after 4 half-moves");
  });

  it("allows approving a small event at once, a large one after its report window", () => {
    expect(canApprove(event())).toBe(true);
    expect(canApprove(event({ large: true, report_window_ends_at: 5_000 }), 4_999)).toBe(false);
    expect(canApprove(event({ large: true, report_window_ends_at: 5_000 }), 5_000)).toBe(true);
    expect(canApprove(event({ approved: true }))).toBe(false);
  });

  it("lists the games to open first", () => {
    const e = event({ games: [
      { game_id: 1, check: { result: "clean" } },
      { game_id: 2, check: { result: "too_short", plies: 0 } },
      { game_id: 3, check: { result: "review" } },
    ] });
    expect(gamesToLookAt(e).map(g => g.game_id)).toEqual([3]);
  });
});

describe("fair play decisions", () => {
  it("lists each flagged player once, for removal from the prizes", () => {
    const e = event({ reasons: [
      { reason: "flagged", games: [1], wallets: ["a", "b"] },
      { reason: "flagged", games: [2], wallets: ["a"] },
      { reason: "review", games: [3] },
    ] });
    expect(flaggedWallets(e)).toEqual(["a", "b"]);
  });

  it("describes a held wager without naming anyone as a cheat", () => {
    const wager = { game_id: "7", white: "w", black: "b", winner: "b", wager_lamports: 500_000_000,
      reason: "flagged", held_at: 1, hold_sig: null };
    expect(describeWager(wager)).toBe("0.5 SOL each, won by black, flagged");
    expect(describeWager({ ...wager, winner: null, reason: "review" })).toBe("0.5 SOL each, drawn, sent to review");
  });
});
