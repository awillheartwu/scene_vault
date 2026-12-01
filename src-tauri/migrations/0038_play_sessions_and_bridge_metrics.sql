CREATE TABLE play_sessions (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    project_version_id TEXT REFERENCES project_versions(id) ON DELETE SET NULL,
    installation_id TEXT REFERENCES project_version_installations(id) ON DELETE SET NULL,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    checkpoint_at TEXT NOT NULL,
    raw_duration_seconds INTEGER NOT NULL DEFAULT 0 CHECK (raw_duration_seconds >= 0),
    idle_deduction_seconds INTEGER NOT NULL DEFAULT 0 CHECK (idle_deduction_seconds >= 0 AND idle_deduction_seconds <= raw_duration_seconds),
    effective_duration_seconds INTEGER NOT NULL DEFAULT 0 CHECK (effective_duration_seconds >= 0),
    source TEXT NOT NULL DEFAULT 'process_launch' CHECK (source IN ('process_launch', 'manual')),
    tracking_mode TEXT NOT NULL DEFAULT 'job_object' CHECK (tracking_mode IN ('job_object', 'process_tree', 'child_wait', 'manual')),
    status TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'completed', 'recovered')),
    root_pid INTEGER,
    executable_name TEXT,
    note TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_play_sessions_project_started ON play_sessions (project_id, started_at DESC);
CREATE INDEX idx_play_sessions_version_started ON play_sessions (project_version_id, started_at DESC);
CREATE INDEX idx_play_sessions_running ON play_sessions (status) WHERE status = 'running';

ALTER TABLE project_version_installations ADD COLUMN detected_script_version TEXT;
ALTER TABLE project_version_installations ADD COLUMN detected_dialogue_count INTEGER;
ALTER TABLE project_version_installations ADD COLUMN detected_dialogue_source TEXT CHECK (detected_dialogue_source IS NULL OR detected_dialogue_source IN ('bridge', 'static_estimate'));
ALTER TABLE project_version_installations ADD COLUMN metrics_detected_at TEXT;
