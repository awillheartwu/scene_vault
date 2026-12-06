ALTER TABLE version_external_syncs ADD COLUMN pending_delivery_uncertain INTEGER NOT NULL DEFAULT 0 CHECK (pending_delivery_uncertain IN (0, 1));

-- Preserve unresolved sends, including revisions newer than a recorded receipt.
UPDATE version_external_syncs
SET pending_delivery_uncertain = 1
WHERE pending_snapshot_json IS NOT NULL
    AND sv_revision > 0
    AND (last_pushed_revision IS NULL OR last_pushed_revision < sv_revision)
    AND last_push_status IN ('pending', 'error')
    AND (last_http_status IS NULL OR last_http_status >= 500
        OR last_http_status = 408 OR last_http_status BETWEEN 200 AND 299);

-- Clear targets that migration 0044 copied from a rejected or mismatched legacy snapshot.
UPDATE version_external_syncs
SET target_work_id = NULL,
    target_work_slug = NULL,
    target_work_title = NULL
WHERE uses_version_work = 0
    AND sv_revision > 0
    AND NOT CASE WHEN json_valid(pending_snapshot_json) THEN
        (last_pushed_revision IS NOT NULL AND (
            json_extract(pending_snapshot_json, '$.svRevision') = last_pushed_revision
            OR (json_type(pending_snapshot_json, '$.svRevision') IS NULL
                AND sv_revision = last_pushed_revision)
        ))
        OR (last_pushed_revision IS NULL AND pending_delivery_uncertain = 1)
    ELSE 0 END;
