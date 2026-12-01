ALTER TABLE play_sessions ADD COLUMN auto_idle_seconds INTEGER NOT NULL DEFAULT 0 CHECK (auto_idle_seconds >= 0);
ALTER TABLE play_sessions ADD COLUMN idle_manually_edited INTEGER NOT NULL DEFAULT 0 CHECK (idle_manually_edited IN (0, 1));
