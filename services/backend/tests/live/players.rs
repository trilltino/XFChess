//! Seats for the live harness: anything that answers "what do you play here?".
//!
//! A seat is either a fixed script or any program that speaks one JSON line each way on
//! its standard input and output, so cheaters can play without being in this repository.
//! On each turn the program gets
//!
//! ```json
//! {"fen": "...", "ply": 12, "moves": ["e2e4", "..."], "clock_ms": [580000, 571000]}
//! ```
//!
//! and answers with one of
//!
//! ```json
//! {"action": "move", "uci": "g1f3", "think_ms": 4200, "report": {"blurred": false, "think_ms": 4200}}
//! {"action": "agree_draw"}
//! {"action": "resign"}
//! ```
//!
//! The harness waits `think_ms` before sending the move, so the server sees the real time.
//! `report` is what the player's app tells the server about the move; leave it out for an
//! app that reports nothing.
#![allow(dead_code)]

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// What a player sees on its turn.
#[derive(Debug, Serialize)]
pub struct Turn<'a> {
    pub fen: &'a str,
    /// Half-moves played so far.
    pub ply: usize,
    pub moves: &'a [String],
    /// Time left for white and black, in milliseconds.
    pub clock_ms: [u64; 2],
}

/// What the player's app tells the server about a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Report {
    pub blurred: bool,
    #[serde(default)]
    pub think_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Move {
        uci: String,
        #[serde(default)]
        think_ms: u32,
        #[serde(default)]
        report: Option<Report>,
    },
    /// Offered and accepted at once: both players agree.
    AgreeDraw,
    Resign,
}

pub trait Player: Send {
    fn name(&self) -> String;
    fn play(&mut self, turn: &Turn) -> Result<Action>;
}

/// One side of a fixed game; when its moves run out it agrees a draw or has no answer.
pub struct Scripted {
    name: String,
    moves: &'static [&'static str],
    draw_at_end: bool,
}

/// Both seats of a fixed game.
pub fn scripted(
    name: &str,
    moves: &'static [&'static str],
    draw_at_end: bool,
) -> [Box<dyn Player>; 2] {
    [0, 1].map(|_| {
        Box::new(Scripted {
            name: name.to_string(),
            moves,
            draw_at_end,
        }) as Box<dyn Player>
    })
}

impl Player for Scripted {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn play(&mut self, turn: &Turn) -> Result<Action> {
        match self.moves.get(turn.ply) {
            Some(uci) => Ok(Action::Move {
                uci: (*uci).to_string(),
                think_ms: 0,
                report: None,
            }),
            None if self.draw_at_end => Ok(Action::AgreeDraw),
            None => bail!("{} has no move at half-move {}", self.name, turn.ply),
        }
    }
}

/// A program speaking the protocol above, started once per game and seat.
pub struct Program {
    name: String,
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
}

impl Program {
    /// `command` is the program and its arguments, separated by spaces.
    pub fn spawn(name: &str, command: &str) -> Result<Self> {
        let mut parts = command.split_whitespace();
        let program = parts.next().context("empty player command")?;
        let mut child = Command::new(program)
            .args(parts)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("start player {name}"))?;
        let stdin = child.stdin.take().context("player stdin")?;
        let out = BufReader::new(child.stdout.take().context("player stdout")?);
        Ok(Self {
            name: name.to_string(),
            child,
            stdin,
            out,
        })
    }
}

impl Player for Program {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn play(&mut self, turn: &Turn) -> Result<Action> {
        writeln!(self.stdin, "{}", serde_json::to_string(turn)?)?;
        self.stdin.flush()?;
        let mut line = String::new();
        if self.out.read_line(&mut line)? == 0 {
            bail!("player {} stopped", self.name);
        }
        serde_json::from_str(&line).with_context(|| format!("player {} answered {line}", self.name))
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
