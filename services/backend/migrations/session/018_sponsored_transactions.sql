-- Player transactions whose network cost the server pays, counted for the daily limits.
-- Rows older than two days are removed by the code that reads them.
CREATE TABLE IF NOT EXISTS sponsored_transactions (
    id         INTEGER PRIMARY KEY,
    wallet     TEXT    NOT NULL,
    action     TEXT    NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sponsored_transactions_created ON sponsored_transactions (created_at);
