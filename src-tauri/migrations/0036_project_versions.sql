CREATE TABLE project_versions (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    version_label TEXT NOT NULL,
    normalized_key TEXT NOT NULL DEFAULT '',
    label_source TEXT NOT NULL DEFAULT 'manual' CHECK (label_source IN ('manual', 'directory', 'script_version')),
    script_version TEXT,
    dialogue_count INTEGER CHECK (dialogue_count IS NULL OR dialogue_count >= 0),
    dialogue_count_source TEXT CHECK (dialogue_count_source IS NULL OR dialogue_count_source IN ('bridge', 'static_estimate', 'manual')),
    source_directory_name TEXT CHECK (source_directory_name IS NULL OR (instr(source_directory_name, '/') = 0 AND instr(source_directory_name, '\') = 0)),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived')),
    is_active INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1)),
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_project_versions_project ON project_versions(project_id, sort_order, created_at);
CREATE UNIQUE INDEX idx_project_versions_active_one ON project_versions(project_id) WHERE is_active = 1;

CREATE TABLE project_version_installations (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    project_version_id TEXT REFERENCES project_versions(id) ON DELETE SET NULL,
    install_directory TEXT NOT NULL,
    directory_name TEXT NOT NULL,
    engine_integration_id TEXT REFERENCES project_engine_integrations(id) ON DELETE SET NULL,
    status TEXT NOT NULL DEFAULT 'present' CHECK (status IN ('present', 'removed')),
    removed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_project_version_installations_project ON project_version_installations(project_id, status);
CREATE INDEX idx_project_version_installations_version ON project_version_installations(project_version_id);
CREATE UNIQUE INDEX idx_project_version_installations_active_dir ON project_version_installations(project_id, install_directory COLLATE NOCASE) WHERE status = 'present';

ALTER TABLE capture_items ADD COLUMN project_version_id TEXT REFERENCES project_versions(id) ON DELETE SET NULL;
CREATE INDEX idx_capture_items_project_version ON capture_items(project_id, project_version_id);
ALTER TABLE capture_sessions ADD COLUMN project_version_id TEXT REFERENCES project_versions(id) ON DELETE SET NULL;
CREATE INDEX idx_capture_sessions_project_version ON capture_sessions(project_id, project_version_id);
