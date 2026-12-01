ALTER TABLE project_version_installations
ADD COLUMN metrics_inclusion TEXT NOT NULL DEFAULT 'auto'
CHECK (metrics_inclusion IN ('auto', 'included', 'excluded'));
