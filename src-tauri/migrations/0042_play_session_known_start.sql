ALTER TABLE play_sessions ADD COLUMN started_at_known INTEGER NOT NULL DEFAULT 1
    CHECK (started_at_known IN (0, 1));

-- Older manual records did not distinguish a supplied date from a placeholder.
UPDATE play_sessions SET started_at_known = 0 WHERE source = 'manual';
