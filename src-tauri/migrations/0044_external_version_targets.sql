ALTER TABLE version_external_syncs ADD COLUMN target_work_id TEXT;
ALTER TABLE version_external_syncs ADD COLUMN target_work_slug TEXT;
ALTER TABLE version_external_syncs ADD COLUMN target_work_title TEXT;
ALTER TABLE version_external_syncs ADD COLUMN uses_version_work INTEGER NOT NULL DEFAULT 0 CHECK (uses_version_work IN (0, 1));

-- A sent snapshot is authoritative even if the project default was subsequently changed.
-- A legacy draft without a work ID can recover its target by replaying its original snapshot.
UPDATE version_external_syncs
SET target_work_id = json_extract(pending_snapshot_json, '$.workId'),
    target_work_slug = json_extract(pending_snapshot_json, '$.workSlug')
WHERE sv_revision > 0 AND json_valid(pending_snapshot_json);

UPDATE version_external_syncs AS s
SET target_work_title = b.external_work_title
FROM project_external_bindings AS b
WHERE s.project_id = b.project_id AND s.profile_id = b.profile_id
    AND s.target_work_id = b.external_work_id;

CREATE INDEX idx_version_external_syncs_profile_version ON version_external_syncs (profile_id, external_version_id);
