use super::*;
use std::{
    borrow::Cow,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread::{self, JoinHandle},
};

async fn seed(pool: &SqlitePool) -> Vec<String> {
    sqlx::query(
        "INSERT INTO projects (id, name) VALUES ('project', 'Game'), ('other', 'Other Game')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO external_connector_profiles (id, name, environment_label, base_url, credential_key) VALUES ('test', 'Test', 'test', 'https://test.invalid', 'test-key'), ('prod', 'Prod', 'prod', 'https://prod.invalid', 'prod-key')")
        .execute(pool).await.unwrap();
    let mut versions = Vec::new();
    for (project, label, count, seconds) in [
        ("project", "S1+S2", 12000, 1200),
        ("project", "S3", 8000, 2300),
        ("project", "Sequel", 3500, 3400),
        ("other", "Translation", 12000, 900),
    ] {
        let id = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO project_versions (id, project_id, version_label, dialogue_count, dialogue_count_source) VALUES (?, ?, ?, ?, 'manual')")
            .bind(&id).bind(project).bind(label).bind(count).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO play_sessions (id, project_id, project_version_id, started_at, checkpoint_at, status, raw_duration_seconds, effective_duration_seconds) VALUES (?, ?, ?, '2026-12-05T00:00:00Z', '2026-12-05T01:00:00Z', 'completed', ?, ?)")
            .bind(Uuid::new_v4().to_string()).bind(project).bind(&id).bind(seconds).bind(seconds).execute(pool).await.unwrap();
        versions.push(id);
    }
    versions
}

fn push(version: &str, profile: &str) -> PushExternalVersionInput {
    PushExternalVersionInput {
        project_id: "project".into(),
        project_version_id: version.into(),
        profile_id: profile.into(),
        note_scope: ExternalNoteScope::None,
        allow_create_draft_work: false,
        draft_title_cn: None,
        draft_title_original: None,
        force_new_revision: false,
        expected_content_fingerprint: None,
    }
}

fn target(
    input: &PushExternalVersionInput,
    work: Option<&str>,
    version: Option<&str>,
) -> SetExternalVersionTargetInput {
    SetExternalVersionTargetInput {
        project_id: input.project_id.clone(),
        project_version_id: input.project_version_id.clone(),
        profile_id: input.profile_id.clone(),
        external_work_id: work.map(str::to_owned),
        external_work_slug: None,
        external_work_title: work.map(str::to_owned),
        external_version_id: version.map(str::to_owned),
        expected_project_default_work_id: Some("WORK-A".into()),
    }
}

async fn set_default(pool: &SqlitePool, profile: &str, work: &str) {
    set_default_with_slug(pool, profile, work, None).await;
}

async fn set_default_with_slug(pool: &SqlitePool, profile: &str, work: &str, slug: Option<&str>) {
    bind_project_external_work(
        pool,
        BindProjectExternalWorkInput {
            project_id: "project".into(),
            profile_id: profile.into(),
            external_work_id: work.into(),
            external_work_slug: slug.map(str::to_owned),
            external_work_title: Some(work.into()),
            editorial_status: None,
            project_version_id: None,
            external_version_id: None,
        },
    )
    .await
    .unwrap();
}

fn receiver(reply: Option<Value>) -> (String, JoinHandle<String>) {
    receiver_with_status("200 OK", reply)
}

fn receiver_with_status(
    status_line: &'static str,
    reply: Option<Value>,
) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("PUT /integrations/sv/playthroughs/"));
        let mut length = None;
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = Some(value.trim().parse().unwrap());
                }
            }
        }
        let mut body = vec![0; length.unwrap()];
        reader.read_exact(&mut body).unwrap();
        if let Some(reply) = reply {
            let reply = reply.to_string();
            write!(stream, "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
        }
        String::from_utf8(body).unwrap()
    });
    (url, server)
}

fn inbox_receipt(version: &str, work: &str, remote_version: &str) -> Value {
    serde_json::json!({
        "svVersionId": version, "workId": work, "versionHistoryId": remote_version,
        "svRevision": 1, "adoptedRevision": 1, "status": "created", "createdDraftWork": false
    })
}

#[tokio::test]
async fn exception_success_preserves_default_and_every_payload_stays_per_release() {
    let pool = crate::db::test_pool().await;
    let versions = seed(&pool).await;
    set_default(&pool, "test", "WORK-A").await;
    crate::services::project_version_service::set_dialogue_total(
        &pool,
        crate::models::version::SetProjectDialogueTotalInput {
            project_id: "project".into(),
            version_ids: Some(versions[..3].to_vec()),
        },
    )
    .await
    .unwrap();
    let sequel = push(&versions[2], "test");
    let initial_preview = preview_external_version_push(&pool, None, push(&versions[2], "test"))
        .await
        .unwrap();
    assert!(!initial_preview.uses_version_work);
    assert_eq!(initial_preview.payload["workId"], "WORK-A");
    set_external_version_target(&pool, target(&sequel, Some("WORK-B"), Some("work-b-old")))
        .await
        .unwrap();
    set_external_version_target(
        &pool,
        target(&sequel, Some("WORK-B"), Some("work-b-current")),
    )
    .await
    .unwrap();
    let mut stale = push(&versions[2], "test");
    stale.expected_content_fingerprint = Some(initial_preview.content_fingerprint);
    let error = send_version(&pool, None, &stale, "http://127.0.0.1:9", "fixture-secret")
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("请重新预览"));
    for (idx, count, seconds, work) in [
        (0, 12000, 1200, "WORK-A"),
        (1, 8000, 2300, "WORK-A"),
        (2, 3500, 3400, "WORK-B"),
    ] {
        let preview = preview_external_version_push(&pool, None, push(&versions[idx], "test"))
            .await
            .unwrap();
        assert_eq!(preview.payload["dialogueCount"], count);
        assert_eq!(preview.payload["playtimeSeconds"], seconds);
        assert_eq!(preview.payload["workId"], work);
        assert_eq!(preview.uses_version_work, idx == 2);
    }
    let (url, server) = receiver(Some(inbox_receipt(
        &versions[2],
        "WORK-B",
        "work-b-current",
    )));
    send_version(&pool, None, &sequel, &url, "fixture-secret")
        .await
        .unwrap();
    let sent: Value = from_json(&server.join().unwrap()).unwrap();
    assert_eq!(sent["dialogueCount"], 3500);
    assert_eq!(sent["playtimeSeconds"], 3400);
    let overview = get_project_external_sync_overview(&pool, "project", "test")
        .await
        .unwrap();
    assert_eq!(overview.bound_work.unwrap().external_work_id, "WORK-A");
    assert_eq!(
        overview.versions[0].target_work_id.as_deref(),
        Some("WORK-B")
    );
    assert_eq!(
        overview.versions[0].external_version_id.as_deref(),
        Some("work-b-current")
    );
    assert!(
        set_external_version_target(&pool, target(&sequel, None, None))
            .await
            .is_err()
    );

    let new_version = crate::services::project_version_service::create_version(
        &pool,
        serde_json::from_value(serde_json::json!({
            "projectId": "project", "versionLabel": "Work A next"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let preview = preview_external_version_push(&pool, None, push(&new_version.id, "test"))
        .await
        .unwrap();
    assert_eq!(preview.payload["workId"], "WORK-A");
    assert!(!preview.uses_version_work);
}

#[tokio::test]
async fn restart_and_default_rebind_preserve_pending_and_adopted_records() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("scene-vault.db");
    let pool = crate::db::connect(&path, true).await.unwrap();
    crate::db::migrate(&pool).await.unwrap();
    let versions = seed(&pool).await;
    set_default(&pool, "test", "WORK-A").await;
    let (pending, adopted, unsent) = (
        push(&versions[0], "test"),
        push(&versions[1], "test"),
        push(&versions[2], "test"),
    );
    set_external_version_target(&pool, target(&pending, None, Some("work-a-one")))
        .await
        .unwrap();
    set_external_version_target(&pool, target(&adopted, None, Some("work-a-two")))
        .await
        .unwrap();
    set_external_version_target(&pool, target(&unsent, None, Some("work-a-three")))
        .await
        .unwrap();
    let (url, server) = receiver(Some(inbox_receipt(&versions[1], "WORK-A", "work-a-two")));
    send_version(&pool, None, &adopted, &url, "fixture-secret")
        .await
        .unwrap();
    let original_adopted_bytes = server.join().unwrap();
    let (url, server) = receiver(None);
    assert!(send_version(&pool, None, &pending, &url, "fixture-secret")
        .await
        .is_err());
    let original_bytes = server.join().unwrap();
    pool.close().await;

    let pool = crate::db::connect(&path, false).await.unwrap();
    set_default(&pool, "test", "NEW").await;
    let mut tx = pool.acquire().await.unwrap();
    let previous = sync_row(&mut tx, &versions[1], "test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(previous.target_work_id.as_deref(), Some("WORK-A"));
    assert_eq!(previous.last_pushed_revision, Some(1));
    assert_eq!(previous.last_adopted_revision, Some(1));
    assert_eq!(
        previous.pending_snapshot_json.as_deref(),
        Some(original_adopted_bytes.as_str())
    );
    assert_eq!(previous.external_version_id.as_deref(), Some("work-a-two"));
    drop(tx);
    let unsent_preview = preview_external_version_push(&pool, None, unsent)
        .await
        .unwrap();
    assert_eq!(unsent_preview.payload["workId"], "NEW");
    assert!(unsent_preview.payload.get("versionId").is_none());
    sqlx::query("UPDATE project_versions SET dialogue_count = 999 WHERE id = ?")
        .bind(&versions[0])
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        set_external_version_target(&pool, target(&pending, Some("NEW"), None))
            .await
            .is_err()
    );
    let delete = crate::models::version::DeleteProjectVersionInput {
        project_id: "project".into(),
        version_id: versions[0].clone(),
        confirm_discard_unsynced_note: false,
        confirm_dialogue_total_change: false,
    };
    let error = crate::services::project_version_service::delete_version(&pool, delete)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("结果未确认"));
    let mut force = push(&versions[0], "test");
    force.force_new_revision = true;
    assert!(preview_external_version_push(&pool, None, force)
        .await
        .is_err());
    let replay = preview_external_version_push(&pool, None, push(&versions[0], "test"))
        .await
        .unwrap();
    assert!(replay.is_replay);
    assert_eq!(replay.payload["workId"], "WORK-A");
    assert_eq!(replay.payload["versionId"], "work-a-one");
    assert_eq!(replay.payload["dialogueCount"], 12000);
    let (url, server) = receiver(Some(inbox_receipt(&versions[0], "WORK-A", "work-a-one")));
    send_version(&pool, None, &pending, &url, "fixture-secret")
        .await
        .unwrap();
    assert_eq!(server.join().unwrap(), original_bytes);
    assert_eq!(
        get_project_external_sync_overview(&pool, "project", "test")
            .await
            .unwrap()
            .bound_work
            .unwrap()
            .external_work_id,
        "NEW"
    );
}

#[tokio::test]
async fn conflicts_include_other_projects_and_known_redirects_and_are_profile_scoped() {
    let pool = crate::db::test_pool().await;
    let versions = seed(&pool).await;
    let one = push(&versions[0], "test");
    let mut translation = push(&versions[3], "test");
    translation.project_id = "other".into();
    set_external_version_target(&pool, target(&one, Some("WORK-A"), Some("old-id")))
        .await
        .unwrap();
    let mut moved = inbox_receipt(&versions[0], "WORK-A", "canonical-id");
    moved["redirectedFromVersionId"] = "old-id".into();
    let (url, server) = receiver(Some(moved));
    send_version(&pool, None, &one, &url, "fixture-secret")
        .await
        .unwrap();
    server.join().unwrap();
    for id in ["canonical-id", "old-id"] {
        let error =
            set_external_version_target(&pool, target(&translation, Some("WORK-A"), Some(id)))
                .await
                .unwrap_err();
        assert!(error.to_string().contains("累计时长"));
        assert!(error.to_string().contains("安装目录"));
    }
    let mut tx = pool.acquire().await.unwrap();
    ensure_sync(&mut tx, "other", &versions[3], "test")
        .await
        .unwrap();
    sqlx::query("UPDATE version_external_syncs SET target_work_id = 'WORK-A', uses_version_work = 1, external_version_id = 'canonical-id' WHERE project_version_id = ? AND profile_id = 'test'")
        .bind(&versions[3]).execute(&mut *tx).await.unwrap();
    drop(tx);
    let error = preview_external_version_push(&pool, None, translation)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("累计时长"));

    let prod = push(&versions[0], "prod");
    set_external_version_target(
        &pool,
        target(&prod, Some("PROD-WORK-A"), Some("canonical-id")),
    )
    .await
    .unwrap();
    let preview = preview_external_version_push(&pool, None, prod)
        .await
        .unwrap();
    assert_eq!(preview.next_revision, 1);
    assert_eq!(preview.payload["workId"], "PROD-WORK-A");
    let mut tx = pool.acquire().await.unwrap();
    let test_row = sync_row(&mut tx, &versions[0], "test")
        .await
        .unwrap()
        .unwrap();
    let prod_row = sync_row(&mut tx, &versions[0], "prod")
        .await
        .unwrap()
        .unwrap();
    assert!(target_locked(&test_row));
    assert!(!target_locked(&prod_row));
    assert!(prod_row.pending_snapshot_json.is_none());
}

#[tokio::test]
async fn migration_restores_only_proven_target_and_preserves_legacy_history() {
    let pool = crate::db::recovery_pool().await.unwrap();
    let prior = sqlx::migrate::Migrator {
        migrations: Cow::Owned(
            crate::db::MIGRATOR
                .iter()
                .filter(|m| m.version < 44)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    prior.run(&pool).await.unwrap();
    let versions = seed(&pool).await;
    sqlx::query("INSERT INTO project_external_bindings (id, project_id, profile_id, external_work_id) VALUES ('binding', 'project', 'test', 'NEW')")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO version_external_syncs (id, project_id, project_version_id, profile_id, external_version_id, sv_revision, last_pushed_revision, pending_snapshot_json) VALUES ('known', 'project', ?, 'test', 'old-version', 4, 4, ?), ('unknown', 'project', ?, 'test', NULL, 3, 3, NULL)")
        .bind(&versions[0]).bind(r#"{"workId":"WORK-A","workSlug":"work-a"}"#).bind(&versions[1]).execute(&pool).await.unwrap();
    crate::db::migrate(&pool).await.unwrap();
    let mut tx = pool.acquire().await.unwrap();
    let known = sync_row(&mut tx, &versions[0], "test")
        .await
        .unwrap()
        .unwrap();
    let unknown = sync_row(&mut tx, &versions[1], "test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(known.target_work_id.as_deref(), Some("WORK-A"));
    assert_eq!(known.target_work_slug.as_deref(), Some("work-a"));
    assert_eq!(known.external_version_id.as_deref(), Some("old-version"));
    assert_eq!(known.last_pushed_revision, Some(4));
    assert!(target_locked(&unknown));
    assert!(unknown.target_work_id.is_none());
    drop(tx);
    let error = preview_external_version_push(&pool, None, push(&versions[1], "test"))
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("无法从历史记录确认"));
}

#[tokio::test]
async fn canonical_work_slug_syncs_project_binding_and_same_work_versions() {
    let pool = crate::db::test_pool().await;
    let versions = seed(&pool).await;
    set_default_with_slug(&pool, "test", "WORK-A", Some("work-a-temp")).await;

    let first = push(&versions[0], "test");
    let mut first_receipt = inbox_receipt(&versions[0], "WORK-A", "work-a-v1");
    first_receipt["workSlug"] = "work-a-temp".into();
    let (url, server) = receiver(Some(first_receipt));
    send_version(&pool, None, &first, &url, "fixture-secret")
        .await
        .unwrap();
    let sent_first: Value = from_json(&server.join().unwrap()).unwrap();
    assert_eq!(sent_first["workSlug"], "work-a-temp");

    // Simulate a prior 404 retry failure with stale slug leaving pending_snapshot_json populated.
    sqlx::query("UPDATE project_versions SET dialogue_count = 12500 WHERE id = ?")
        .bind(&versions[0])
        .execute(&pool)
        .await
        .unwrap();
    let (url, server) = receiver_with_status(
        "404 Not Found",
        Some(serde_json::json!({ "code": "SV_WORK_NOT_FOUND" })),
    );
    assert!(send_version(&pool, None, &first, &url, "fixture-secret")
        .await
        .is_err());
    let failed_rev2: Value = from_json(&server.join().unwrap()).unwrap();
    assert_eq!(failed_rev2["svRevision"], 2);
    assert_eq!(failed_rev2["workSlug"], "work-a-temp");

    let second = push(&versions[1], "test");
    set_external_version_target(&pool, target(&second, None, Some("work-a-v2")))
        .await
        .unwrap();
    let mut renamed_receipt = inbox_receipt(&versions[1], "WORK-A", "work-a-v2");
    renamed_receipt["workSlug"] = "work-a-canonical".into();
    let (url, server) = receiver(Some(renamed_receipt));
    send_version(&pool, None, &second, &url, "fixture-secret")
        .await
        .unwrap();
    let sent_second: Value = from_json(&server.join().unwrap()).unwrap();
    assert_eq!(sent_second["workId"], "WORK-A");
    assert_eq!(sent_second["workSlug"], "work-a-temp");

    let overview = get_project_external_sync_overview(&pool, "project", "test")
        .await
        .unwrap();
    let bound = overview.bound_work.unwrap();
    assert_eq!(bound.external_work_id, "WORK-A");
    assert_eq!(
        bound.external_work_slug.as_deref(),
        Some("work-a-canonical")
    );
    let first_sync = overview
        .versions
        .iter()
        .find(|row| row.project_version_id == versions[0])
        .unwrap();
    let second_sync = overview
        .versions
        .iter()
        .find(|row| row.project_version_id == versions[1])
        .unwrap();
    assert_eq!(
        first_sync.target_work_slug.as_deref(),
        Some("work-a-canonical")
    );
    assert_eq!(
        second_sync.target_work_slug.as_deref(),
        Some("work-a-canonical")
    );

    // Generating a new revision for the failed historical version or the just-sent version
    // must use the canonical slug rather than pinning the stale slug from pending_snapshot_json.
    let first_next = preview_external_version_push(&pool, None, push(&versions[0], "test"))
        .await
        .unwrap();
    assert!(!first_next.is_replay);
    assert_eq!(first_next.next_revision, 3);
    assert_eq!(first_next.payload["workSlug"], "work-a-canonical");

    let second_next = preview_external_version_push(&pool, None, push(&versions[1], "test"))
        .await
        .unwrap();
    assert!(!second_next.is_replay);
    assert_eq!(second_next.next_revision, 2);
    assert_eq!(second_next.payload["workSlug"], "work-a-canonical");

    let unsent_preview = preview_external_version_push(&pool, None, push(&versions[2], "test"))
        .await
        .unwrap();
    assert_eq!(unsent_preview.payload["workId"], "WORK-A");
    assert_eq!(unsent_preview.payload["workSlug"], "work-a-canonical");

    let new_version = crate::services::project_version_service::create_version(
        &pool,
        serde_json::from_value(serde_json::json!({
            "projectId": "project", "versionLabel": "Work A next"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let new_input = push(&new_version.id, "test");
    let new_preview = preview_external_version_push(&pool, None, push(&new_version.id, "test"))
        .await
        .unwrap();
    assert_eq!(new_preview.payload["workId"], "WORK-A");
    assert_eq!(new_preview.payload["workSlug"], "work-a-canonical");

    let mut new_receipt = inbox_receipt(&new_version.id, "WORK-A", "work-a-v3");
    new_receipt["workSlug"] = "work-a-canonical".into();
    let (url, server) = receiver(Some(new_receipt));
    send_version(&pool, None, &new_input, &url, "fixture-secret")
        .await
        .unwrap();
    let sent_new: Value = from_json(&server.join().unwrap()).unwrap();
    assert_eq!(sent_new["workId"], "WORK-A");
    assert_eq!(sent_new["workSlug"], "work-a-canonical");
}

#[tokio::test]
async fn exception_work_slug_rename_preserves_project_default_slug() {
    let pool = crate::db::test_pool().await;
    let versions = seed(&pool).await;
    set_default_with_slug(&pool, "test", "WORK-A", Some("work-a")).await;

    let exception = push(&versions[2], "test");
    let mut exception_target = target(&exception, Some("WORK-B"), Some("work-b-v1"));
    exception_target.external_work_slug = Some("work-b".into());
    set_external_version_target(&pool, exception_target)
        .await
        .unwrap();

    let mut receipt = inbox_receipt(&versions[2], "WORK-B", "work-b-v1");
    receipt["workSlug"] = "work-b-new".into();
    let (url, server) = receiver(Some(receipt));
    send_version(&pool, None, &exception, &url, "fixture-secret")
        .await
        .unwrap();
    let sent: Value = from_json(&server.join().unwrap()).unwrap();
    assert_eq!(sent["workId"], "WORK-B");
    assert_eq!(sent["workSlug"], "work-b");

    let overview = get_project_external_sync_overview(&pool, "project", "test")
        .await
        .unwrap();
    let bound = overview.bound_work.unwrap();
    assert_eq!(bound.external_work_id, "WORK-A");
    assert_eq!(bound.external_work_slug.as_deref(), Some("work-a"));

    let exception_sync = overview
        .versions
        .iter()
        .find(|row| row.project_version_id == versions[2])
        .unwrap();
    assert_eq!(exception_sync.target_work_id.as_deref(), Some("WORK-B"));
    assert_eq!(
        exception_sync.target_work_slug.as_deref(),
        Some("work-b-new")
    );

    let default_preview = preview_external_version_push(&pool, None, push(&versions[0], "test"))
        .await
        .unwrap();
    assert_eq!(default_preview.payload["workId"], "WORK-A");
    assert_eq!(default_preview.payload["workSlug"], "work-a");

    let exception_next = preview_external_version_push(&pool, None, push(&versions[2], "test"))
        .await
        .unwrap();
    assert_eq!(exception_next.payload["workId"], "WORK-B");
    assert_eq!(exception_next.payload["workSlug"], "work-b-new");
}

#[tokio::test]
async fn forward_unc_is_redacted_and_blocked_in_frozen_notes() {
    let pool = crate::db::test_pool().await;
    let versions = seed(&pool).await;
    set_default(&pool, "test", "WORK-A").await;
    let preview = preview_external_version_push(&pool, None, push(&versions[2], "test"))
        .await
        .unwrap();
    let mut payload: ExternalVersionPayload = serde_json::from_value(preview.payload).unwrap();
    for path in [
        "//host/share/dir/file.png",
        "//server/docs/note.md",
        "//host/share",
    ] {
        payload.notes = Some(path.into());
        assert!(validate_frozen_privacy(&payload).is_err());
        payload.notes = sanitize_outbound_notes(path, &mut Vec::new());
        assert_eq!(payload.notes.as_deref(), Some("[本地路径已脱敏]"));
        validate_frozen_privacy(&payload).unwrap();
    }
    for (path, label) in [
        ("NAS://server/private/shot.png", "NAS:"),
        ("path://host/share/a.md", "path:"),
        ("file://host/share/a.md", ""),
        ("smb://host/share/a.md", ""),
    ] {
        payload.notes = Some(path.into());
        assert!(validate_frozen_privacy(&payload).is_err());
        payload.notes = sanitize_outbound_notes(path, &mut Vec::new());
        assert_eq!(payload.notes, Some(format!("{label}[本地路径已脱敏]")));
        validate_frozen_privacy(&payload).unwrap();
    }
    for url in [
        "https://example.com/a/b",
        "http://example.com/a/b",
        "HTTPS://example.com/a/b",
    ] {
        payload.notes = sanitize_outbound_notes(url, &mut Vec::new());
        assert_eq!(payload.notes.as_deref(), Some(url));
        validate_frozen_privacy(&payload).unwrap();
    }
}
