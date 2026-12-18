import { describe, expect, it } from "vitest";
import { boardFromFen, moveRows, sol, START_FEN } from "./caseFile";

describe("case file", () => {
  it("reads a board from a FEN, rank 8 first", () => {
    const board = boardFromFen(START_FEN);
    expect(board[0].join("")).toBe("♜♞♝♛♚♝♞♜");
    expect(board[4].every(square => square === "")).toBe(true);
    expect(board[7][4]).toBe("♔");
  });

  it("gives an empty board for a missing or broken FEN", () => {
    expect(boardFromFen(null).flat().every(s => s === "")).toBe(true);
    expect(boardFromFen("8/8 w").flat().length).toBe(64);
  });

  it("joins moves with the time taken and the engine's view", () => {
    const moves = [
      { ply: 0, uci: "e2e4", san: "e4", fen_after: null, player: "W", at: 0, think_ms: 1500, left_window: false },
      { ply: 1, uci: "e7e5", san: null, fen_after: null, player: "B", at: 0, think_ms: null, left_window: true },
    ];
    const rows = moveRows(moves, [{ ply: 0, move_uci: "e2e4", cpl: 12, is_t1: true }]);
    expect(rows[0]).toEqual({ ply: 0, move: "e4", side: "white", think: "1.5 s", leftWindow: false, loss: 12, engineFirst: true });
    expect(rows[1]).toEqual({ ply: 1, move: "e7e5", side: "black", think: "–", leftWindow: true, loss: null, engineFirst: null });
  });

  it("shows stakes in SOL", () => {
    expect(sol(500_000_000)).toBe("0.5 SOL");
    expect(sol(1_234_567)).toBe("0.001 SOL");
  });
});
