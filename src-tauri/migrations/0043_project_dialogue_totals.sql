CREATE TABLE project_dialogue_totals (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE project_dialogue_total_versions (
    project_id TEXT NOT NULL REFERENCES project_dialogue_totals(project_id) ON DELETE CASCADE,
    project_version_id TEXT PRIMARY KEY REFERENCES project_versions(id) ON DELETE CASCADE ON UPDATE CASCADE
);
CREATE INDEX idx_project_dialogue_total_versions_project ON project_dialogue_total_versions (project_id);
