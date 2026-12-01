CREATE TABLE external_connector_profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    environment_label TEXT NOT NULL DEFAULT 'custom',
    base_url TEXT NOT NULL,
    credential_key TEXT NOT NULL UNIQUE,
    token_prefix TEXT,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    last_health_status TEXT CHECK (last_health_status IS NULL OR last_health_status IN ('ok', 'unauthorized', 'error')),
    last_health_protocol_version INTEGER,
    last_health_message TEXT,
    last_health_checked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE UNIQUE INDEX idx_external_connector_profiles_default ON external_connector_profiles (is_default) WHERE is_default = 1;

CREATE TABLE project_external_bindings (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    profile_id TEXT NOT NULL REFERENCES external_connector_profiles(id) ON DELETE CASCADE,
    external_work_id TEXT NOT NULL,
    external_work_slug TEXT,
    external_work_title TEXT,
    editorial_status TEXT,
    bound_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (project_id, profile_id)
);
CREATE INDEX idx_project_external_bindings_profile ON project_external_bindings (profile_id);

CREATE TABLE version_external_syncs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    project_version_id TEXT NOT NULL REFERENCES project_versions(id) ON DELETE CASCADE,
    profile_id TEXT NOT NULL REFERENCES external_connector_profiles(id) ON DELETE CASCADE,
    external_version_id TEXT,
    last_redirected_from_version_id TEXT,
    sv_revision INTEGER NOT NULL DEFAULT 0 CHECK (sv_revision >= 0),
    pending_snapshot_json TEXT,
    pending_content_fingerprint TEXT,
    last_pushed_revision INTEGER,
    last_adopted_revision INTEGER,
    last_push_status TEXT CHECK (last_push_status IS NULL OR last_push_status IN ('pending', 'created', 'updated', 'idempotent', 'conflict', 'unauthorized', 'error')),
    last_http_status INTEGER,
    last_error_code TEXT,
    last_error_message TEXT,
    last_pushed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (project_version_id, profile_id)
);
CREATE INDEX idx_version_external_syncs_project_profile ON version_external_syncs (project_id, profile_id);
