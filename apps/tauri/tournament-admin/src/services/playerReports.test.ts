import { describe, expect, it } from "vitest";
import { describeReport } from "./playerReports";

describe("player reports", () => {
  const report = { id: 1, reporter: "Reporter111", reported: "Suspect2222", game_id: "42", reason: "", created_at: 0, reporters_total: 1 };

  it("names the players, the game and the age", () => {
    expect(describeReport(report, 7_200)).toBe("Suspec… reported by Report… in game 42, 2 h ago");
  });

  it("says when several players reported the same wallet", () => {
    expect(describeReport({ ...report, reporters_total: 3 }, 3 * 86_400)).toBe(
      "Suspec… reported by Report… in game 42, 3 days ago · reported by 3 players",
    );
  });
});
