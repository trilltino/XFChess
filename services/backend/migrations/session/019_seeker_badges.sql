-- Seeker Genesis Token badge (cosmetic only). One row per wallet: the SGT mint last
-- seen in it, or NULL for none. A mint is recorded on one wallet at a time.
CREATE TABLE IF NOT EXISTS seeker_badges (
    wallet     TEXT    PRIMARY KEY,
    sgt_mint   TEXT    UNIQUE,
    checked_at INTEGER NOT NULL        -- unix milliseconds; 0 forces a new check
);
