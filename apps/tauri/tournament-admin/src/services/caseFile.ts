import type { CaseEval, CaseMove } from "./api";

const GLYPHS: Record<string, string> = {
  K: "♔", Q: "♕", R: "♖", B: "♗", N: "♘", P: "♙",
  k: "♚", q: "♛", r: "♜", b: "♝", n: "♞", p: "♟",
};

/** The board in a FEN as eight rows of eight squares, rank 8 first; empty squares are "". */
export function boardFromFen(fen: string | null | undefined): string[][] {
  const empty = () => Array.from({ length: 8 }, () => Array<string>(8).fill(""));
  if (!fen) return empty();
  const ranks = fen.split(" ")[0]?.split("/") ?? [];
  if (ranks.length !== 8) return empty();
  return ranks.map(rank => {
    const row: string[] = [];
    for (const c of rank) {
      if (/[1-8]/.test(c)) row.push(...Array<string>(Number(c)).fill(""));
      else row.push(GLYPHS[c] ?? "?");
    }
    return row.length === 8 ? row : Array<string>(8).fill("");
  });
}

export const START_FEN = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

export interface MoveRow {
  ply: number;
  move: string;
  side: "white" | "black";
  think: string;
  leftWindow: boolean;
  loss: number | null;
  engineFirst: boolean | null;
}

/** One row per half-move: the move, the time taken, a lost window, and the engine's view. */
export function moveRows(moves: CaseMove[], evals: CaseEval[] | null | undefined): MoveRow[] {
  const byPly = new Map((evals ?? []).map(e => [e.ply, e]));
  return moves.map((m, i) => {
    const e = byPly.get(m.ply) ?? byPly.get(i);
    return {
      ply: m.ply,
      move: m.san || m.uci,
      side: i % 2 === 0 ? "white" : "black",
      think: m.think_ms === null ? "–" : `${(m.think_ms / 1000).toFixed(1)} s`,
      leftWindow: m.left_window === true,
      loss: e ? e.cpl : null,
      engineFirst: e ? e.is_t1 : null,
    };
  });
}

/** Lamports as SOL with up to three decimals. */
export function sol(lamports: number): string {
  return `${Number((lamports / 1e9).toFixed(3))} SOL`;
}
