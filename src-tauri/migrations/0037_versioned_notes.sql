CREATE TABLE project_notes_v2 (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    project_version_id TEXT REFERENCES project_versions(id) ON DELETE CASCADE,
    destination_directory TEXT,
    remote_path TEXT,
    content TEXT NOT NULL DEFAULT '',
    content_revision INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL DEFAULT 'local_only'
        CHECK (status IN ('local_only', 'synced', 'pending', 'failed', 'conflict')),
    attempt_count INTEGER NOT NULL DEFAULT 0,
    next_retry_at TEXT,
    last_synced_content TEXT,
    conflict_backup_path TEXT,
    error_message TEXT,
    synced_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

INSERT INTO project_notes_v2 (
    id, project_id, project_version_id, destination_directory, remote_path,
    content, content_revision, status, attempt_count, next_retry_at,
    last_synced_content, conflict_backup_path, error_message, synced_at,
    created_at, updated_at
)
SELECT id, project_id, NULL, destination_directory, remote_path,
    content, 1, status, attempt_count, next_retry_at,
    last_synced_content, NULL, error_message, synced_at, created_at, updated_at
FROM project_notes;

DROP TABLE project_notes;
ALTER TABLE project_notes_v2 RENAME TO project_notes;

CREATE UNIQUE INDEX idx_project_notes_root_unique ON project_notes(project_id)
    WHERE project_version_id IS NULL;
CREATE UNIQUE INDEX idx_project_notes_version_unique ON project_notes(project_id, project_version_id)
    WHERE project_version_id IS NOT NULL;
CREATE INDEX idx_project_notes_status ON project_notes(status);
