-- Who played each free lobby game, so both can agree on a rematch after the relay room is
-- gone (signing/p2p_relay/rematch.rs). Rows are dropped after a day.
CREATE TABLE IF NOT EXISTS casual_pairs (
    game_id           TEXT    PRIMARY KEY,
    host_node_id      TEXT    NOT NULL,
    joiner_node_id    TEXT    NOT NULL,
    host_name         TEXT    NOT NULL,
    joiner_name       TEXT    NOT NULL,
    base_time_seconds INTEGER NOT NULL,
    increment_seconds INTEGER NOT NULL,
    created_at        INTEGER NOT NULL,
    host_wants        INTEGER NOT NULL DEFAULT 0,
    joiner_wants      INTEGER NOT NULL DEFAULT 0,
    host_left         INTEGER NOT NULL DEFAULT 0,
    joiner_left       INTEGER NOT NULL DEFAULT 0,
    new_game_id       TEXT
);

CREATE INDEX IF NOT EXISTS idx_casual_pairs_created ON casual_pairs (created_at);
