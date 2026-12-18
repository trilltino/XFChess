import { describe, expect, it } from "vitest";
import type { FairPlayCase } from "./api";
import { caseKind, describeCase, describeDecision } from "./fairPlayCases";

const base: FairPlayCase = {
  id: 1,
  kind: "linked_players",
  game_id: "42",
  tournament_id: null,
  wallets: ["Alice11111", "Bobby22222"],
  note: "same device",
  status: "open",
  decision: null,
  decision_note: null,
  decided_by: null,
  decided_at: null,
  opened_at: 0,
};

describe("fair play cases", () => {
  it("names the kind, the game, the players and the age", () => {
    expect(describeCase(base, 7_200)).toBe("Linked wallets: game 42 · Alice1… and Bobby2… · opened 2 h ago");
  });

  it("names the event of an event case, and of a tournament game", () => {
    expect(describeCase({ ...base, kind: "rating_drop", game_id: null, tournament_id: 9, wallets: ["Carol33333"] }, 3 * 86_400)).toBe(
      "Rating fell before a rated event: event 9 · Carol3… · opened 3 days ago",
    );
    expect(describeCase({ ...base, tournament_id: 9 }, 60)).toBe(
      "Linked wallets: game 42 (event 9) · Alice1… and Bobby2… · opened under an hour ago",
    );
  });

  it("shows an unknown kind as it is", () => {
    expect(caseKind("something_new")).toBe("something_new");
  });

  it("describes a decision only once the case is closed", () => {
    expect(describeDecision(base)).toBeNull();
    expect(describeDecision({ ...base, status: "closed", decision: "no_action", decision_note: "brothers" })).toBe("No action: brothers");
    expect(describeDecision({ ...base, status: "closed", decision: "paid_as_played" })).toBe("paid as played");
  });
});
