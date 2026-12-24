import { expect, it } from "vitest";
import { defaultRoundsFor, roundsWithoutRematch } from "./CreateTournament";

it("counts the rounds a field plays before a rematch, one more for an odd field", () => {
  expect([2, 3, 4, 5, 8].map(players => roundsWithoutRematch(players))).toEqual([1, 3, 3, 5, 7]);
});

it("suggests five rounds, fewer when the capacity cannot fill five without a rematch", () => {
  expect([2, 4, 8, 16, 256].map(capacity => defaultRoundsFor(capacity))).toEqual([1, 3, 5, 5, 5]);
});
