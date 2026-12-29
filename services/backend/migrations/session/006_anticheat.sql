-- Anti-cheat: the analysis queue, per-game verdicts, rolling per-player stats,
-- client move telemetry and multi-account linkage signals.

-- Finalized games waiting for engine analysis. Higher priority is checked first:
-- tournament games, then wagers by size in lamports, then free games.
CREATE TABLE IF NOT EXISTS anticheat_queue (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id     TEXT    NOT NULL UNIQUE,
    queued_at   INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    attempts    INTEGER NOT NULL DEFAULT 0,
    last_error  TEXT,
    priority    INTEGER NOT NULL DEFAULT 0
);
ALTER TABLE anticheat_queue ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_acqueue_queued ON anticheat_queue (queued_at);

-- One verdict per (game, engine version).
CREATE TABLE IF NOT EXISTS anticheat_verdicts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id         TEXT    NOT NULL,
    engine_version  TEXT    NOT NULL DEFAULT 'stockfish',
    analysis_depth  INTEGER NOT NULL DEFAULT 18,  -- searches limited by depth, before nodes
    analysis_nodes  INTEGER NOT NULL DEFAULT 0,   -- positions searched per position
    white_pubkey    TEXT    NOT NULL,
    black_pubkey    TEXT    NOT NULL,
    white_verdict   TEXT    NOT NULL,   -- Clean | Review | Flag
    black_verdict   TEXT    NOT NULL,
    white_score     REAL    NOT NULL,   -- 0.0-1.0
    black_score     REAL    NOT NULL,
    white_signals   TEXT    NOT NULL,   -- JSON evidence from the detector
    black_signals   TEXT    NOT NULL,
    report_path     TEXT,               -- report on disk, Review/Flag only
    analysed_at     INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    UNIQUE(game_id, engine_version)
);
ALTER TABLE anticheat_verdicts ADD COLUMN analysis_nodes INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_acverdicts_white ON anticheat_verdicts (white_pubkey, analysed_at);
CREATE INDEX IF NOT EXISTS idx_acverdicts_black ON anticheat_verdicts (black_pubkey, analysed_at);

-- Covered by UNIQUE(game_id, engine_version).
DROP INDEX IF EXISTS idx_acverdicts_game;

-- Every engine result of a full analysis, so a game can be judged again, by a later
-- detector or for an appeal, with exactly the same numbers.
CREATE TABLE IF NOT EXISTS anticheat_analyses (
    game_id         TEXT    NOT NULL,
    engine_version  TEXT    NOT NULL,
    evals           TEXT    NOT NULL,   -- JSON, one entry per ply in order, both sides
    analysed_at     INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    PRIMARY KEY (game_id, engine_version)
);

-- Running statistics per player, written by xfchess-anticheat.
CREATE TABLE IF NOT EXISTS player_anticheat_stats (
    pubkey           TEXT    PRIMARY KEY,
    games_analysed   INTEGER NOT NULL DEFAULT 0,
    lifetime_cpl     REAL    NOT NULL DEFAULT 0.0,   -- running average
    last_30_cpls     TEXT    NOT NULL DEFAULT '[]',  -- JSON, newest first
    last_30_t1s      TEXT    NOT NULL DEFAULT '[]',  -- JSON t1_rate per game
    flags_received   INTEGER NOT NULL DEFAULT 0,
    reviews_received INTEGER NOT NULL DEFAULT 0,
    last_updated     INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    running_score    REAL    NOT NULL DEFAULT 0.0    -- kept by the detector, across games
);
ALTER TABLE player_anticheat_stats ADD COLUMN running_score REAL NOT NULL DEFAULT 0.0;

-- Client telemetry per ply, first write wins. think_ms is a client claim,
-- audited against server wall-clock time before scoring.
CREATE TABLE IF NOT EXISTS move_telemetry (
    game_id     TEXT    NOT NULL,
    move_number INTEGER NOT NULL,
    color       TEXT    NOT NULL,            -- 'white' | 'black', must match ply parity
    blurred     INTEGER NOT NULL DEFAULT 0,  -- window lost focus since the previous move
    think_ms    INTEGER,
    reported_at INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    PRIMARY KEY (game_id, move_number)
);
ALTER TABLE move_telemetry ADD COLUMN think_ms INTEGER;

-- Linkage signals per wallet across tournaments: flagged asks for manual
-- review, hard_blocked keeps the wallet out of prize events.
CREATE TABLE IF NOT EXISTS account_linkage (
    wallet        TEXT    PRIMARY KEY,
    funder        TEXT,
    device_hash   TEXT,
    ip_count      INTEGER NOT NULL DEFAULT 0,
    flagged       INTEGER NOT NULL DEFAULT 0,
    hard_blocked  INTEGER NOT NULL DEFAULT 0,
    first_seen    INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    last_seen     INTEGER NOT NULL DEFAULT (strftime('%s','now'))
);

CREATE INDEX IF NOT EXISTS idx_linkage_funder ON account_linkage (funder);
CREATE INDEX IF NOT EXISTS idx_linkage_device ON account_linkage (device_hash);

-- Wagers held on chain for a person's decision (signing/wager_hold.rs). One row per
-- held game; the decision is the admin's and is final.
CREATE TABLE IF NOT EXISTS wager_holds (
    game_id         TEXT    PRIMARY KEY,
    white           TEXT    NOT NULL,
    black           TEXT    NOT NULL,
    winner          TEXT,
    wager_lamports  INTEGER NOT NULL,
    reason          TEXT    NOT NULL,
    held_at         INTEGER NOT NULL,
    hold_sig        TEXT,
    decision        TEXT,
    decision_note   TEXT,
    decided_at      INTEGER,
    decision_sig    TEXT,
    currency        TEXT    NOT NULL DEFAULT 'SOL', -- 'USDC': the stake is in stake_units
    stake_units     INTEGER NOT NULL DEFAULT 0
);
ALTER TABLE wager_holds ADD COLUMN currency TEXT NOT NULL DEFAULT 'SOL';
ALTER TABLE wager_holds ADD COLUMN stake_units INTEGER NOT NULL DEFAULT 0;

-- Player reports (signing/player_reports.rs): one per reporter and game. A report
-- queues the reported player's recent games for a full check; it decides nothing.
CREATE TABLE IF NOT EXISTS player_reports (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    reporter    TEXT    NOT NULL,
    reported    TEXT    NOT NULL,
    game_id     TEXT    NOT NULL,
    reason      TEXT    NOT NULL DEFAULT '',
    created_at  INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    UNIQUE(reporter, game_id)
);

CREATE INDEX IF NOT EXISTS idx_player_reports_reported ON player_reports (reported, created_at);
CREATE INDEX IF NOT EXISTS idx_player_reports_reporter ON player_reports (reporter, created_at);

-- What links wallets that may belong to one person (signing/linkage.rs): the device and
-- network a wallet played from, as keyed hashes, and the wallet that first sent it money.
CREATE TABLE IF NOT EXISTS wallet_signals (
    wallet      TEXT    NOT NULL,
    kind        TEXT    NOT NULL,
    value       TEXT    NOT NULL,
    first_seen  INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    last_seen   INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    PRIMARY KEY (wallet, kind, value)
);

CREATE INDEX IF NOT EXISTS idx_wallet_signals_value ON wallet_signals (kind, value);

-- Wallets whose first funder was looked up on chain. outcome is found, none or failed;
-- failed lookups are tried again.
CREATE TABLE IF NOT EXISTS funder_lookups (
    wallet      TEXT    PRIMARY KEY,
    outcome     TEXT    NOT NULL,
    attempts    INTEGER NOT NULL DEFAULT 1,
    looked_at   INTEGER NOT NULL
);

-- One row per finished game with something at stake or a player still building a history,
-- for the checks on pairs of players and on a player's results (signing/fair_play_cases.rs).
CREATE TABLE IF NOT EXISTS fair_play_results (
    game_id         TEXT    PRIMARY KEY,
    white           TEXT    NOT NULL,
    black           TEXT    NOT NULL,
    winner          TEXT,
    plies           INTEGER NOT NULL,
    opening         TEXT    NOT NULL DEFAULT '',
    wager_lamports  INTEGER NOT NULL DEFAULT 0,
    tournament_id   INTEGER,
    white_elo       INTEGER NOT NULL DEFAULT 0,
    black_elo       INTEGER NOT NULL DEFAULT 0,
    ended_at        INTEGER NOT NULL,
    currency        TEXT    NOT NULL DEFAULT 'SOL', -- 'USDC': the stake is in stake_units
    stake_units     INTEGER NOT NULL DEFAULT 0
);
ALTER TABLE fair_play_results ADD COLUMN currency TEXT NOT NULL DEFAULT 'SOL';
ALTER TABLE fair_play_results ADD COLUMN stake_units INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_fair_play_results_pair  ON fair_play_results (white, black);
CREATE INDEX IF NOT EXISTS idx_fair_play_results_white ON fair_play_results (white, ended_at);
CREATE INDEX IF NOT EXISTS idx_fair_play_results_black ON fair_play_results (black, ended_at);

-- Fair play cases (signing/fair_play_cases.rs): something a person has to look at that is
-- not a single game's engine result, such as linked wallets meeting for money or a pair
-- of players whose games look arranged. An open case holds the game's wager, or the
-- event's prizes. wallets is a JSON array. dedupe_key stops the same case opening twice.
CREATE TABLE IF NOT EXISTS fair_play_cases (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    kind            TEXT    NOT NULL,
    game_id         TEXT,
    tournament_id   INTEGER,
    wallets         TEXT    NOT NULL DEFAULT '[]',
    note            TEXT    NOT NULL DEFAULT '',
    status          TEXT    NOT NULL DEFAULT 'open',
    decision        TEXT,
    decision_note   TEXT,
    decided_by      TEXT,
    decided_at      INTEGER,
    opened_at       INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    dedupe_key      TEXT    NOT NULL UNIQUE
);

CREATE INDEX IF NOT EXISTS idx_fair_play_cases_game       ON fair_play_cases (game_id, status);
CREATE INDEX IF NOT EXISTS idx_fair_play_cases_tournament ON fair_play_cases (tournament_id, status);
CREATE INDEX IF NOT EXISTS idx_fair_play_cases_status     ON fair_play_cases (status, opened_at);

-- What players and the admin say about a game or event under review
-- (signing/fair_play_reviews.rs). subject is game:ID or event:ID. kind is statement (a
-- player explains), message (the admin writes to a player) or decision (the outcome,
-- as the player is told it). Every decision is kept here with its time.
CREATE TABLE IF NOT EXISTS fair_play_messages (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    subject     TEXT    NOT NULL,
    wallet      TEXT    NOT NULL,
    author      TEXT    NOT NULL,
    kind        TEXT    NOT NULL,
    body        TEXT    NOT NULL,
    created_at  INTEGER NOT NULL DEFAULT (strftime('%s','now'))
);

CREATE INDEX IF NOT EXISTS idx_fair_play_messages_wallet  ON fair_play_messages (wallet, created_at);
CREATE INDEX IF NOT EXISTS idx_fair_play_messages_subject ON fair_play_messages (subject, created_at);

-- Appeals against a decision: one per player and subject, read and decided by a person.
-- status is open, decision_stands or decision_changed.
CREATE TABLE IF NOT EXISTS fair_play_appeals (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    subject         TEXT    NOT NULL,
    wallet          TEXT    NOT NULL,
    body            TEXT    NOT NULL,
    status          TEXT    NOT NULL DEFAULT 'open',
    decision_note   TEXT,
    decided_at      INTEGER,
    created_at      INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    UNIQUE(subject, wallet)
);

CREATE INDEX IF NOT EXISTS idx_fair_play_appeals_status ON fair_play_appeals (status, created_at);
