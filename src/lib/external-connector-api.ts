import { invoke as tauriInvoke } from "@tauri-apps/api/core";

async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await tauriInvoke<T>(command, args);
  } catch (error) {
    void tauriInvoke("record_client_event", {
      input: {
        level: "error",
        module: "ipc",
        event: "command_failed",
        message: `${command} failed: ${error instanceof Error ? error.message : String(error)}`,
        operationId: command,
        outcome: "failed",
        errorCode: "tauri_invoke_error",
      },
    }).catch(() => undefined);
    throw error;
  }
}

export type ExternalHealthStatus = "ok" | "unauthorized" | "error";
export type ExternalPushStatus =
  | "pending"
  | "created"
  | "updated"
  | "idempotent"
  | "conflict"
  | "unauthorized"
  | "error";
export type ExternalNoteScope = "version" | "project" | "none";

export interface ExternalConnectorProfile {
  id: string;
  name: string;
  environmentLabel: string;
  baseUrl: string;
  tokenPrefix: string | null;
  enabled: boolean;
  isDefault: boolean;
  lastHealthStatus: ExternalHealthStatus | null;
  lastHealthProtocolVersion: number | null;
  lastHealthMessage: string | null;
  lastHealthCheckedAt: string | null;
  createdAt: string;
  updatedAt: string;
  hasSecret: boolean;
}

export interface UpsertExternalConnectorProfileInput {
  id?: string | null;
  name: string;
  environmentLabel?: string;
  baseUrl: string;
  token?: string | null;
  enabled?: boolean;
  isDefault?: boolean;
}

export interface ExternalConnectorHealth {
  protocolVersion: number;
  tokenPrefix?: string | null;
}

export interface ProjectExternalBinding {
  id: string;
  projectId: string;
  profileId: string;
  externalWorkId: string;
  externalWorkSlug: string | null;
  externalWorkTitle: string | null;
  editorialStatus: string | null;
  boundAt: string;
  updatedAt: string;
}

export interface VersionExternalSync {
  id: string;
  projectId: string;
  projectVersionId: string;
  profileId: string;
  externalVersionId: string | null;
  lastRedirectedFromVersionId: string | null;
  svRevision: number;
  pendingSnapshotJson: string | null;
  pendingContentFingerprint: string | null;
  lastPushedRevision: number | null;
  lastAdoptedRevision: number | null;
  lastPushStatus: ExternalPushStatus | null;
  lastHttpStatus: number | null;
  lastErrorCode: string | null;
  lastErrorMessage: string | null;
  lastPushedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface ProjectExternalSyncOverview {
  projectId: string;
  profileId: string;
  boundWork: ProjectExternalBinding | null;
  versions: VersionExternalSync[];
}

export interface MatchExternalWorkInput {
  profileId: string;
  workId?: string | null;
  slug?: string | null;
  title?: string | null;
  versionId?: string | null;
}

export interface ExternalWorkMatchResult {
  workId: string;
  workSlug: string | null;
  titleCn: string | null;
  titleOriginal: string | null;
  editorialStatus: string | null;
  canonicalVersionId: string | null;
  redirectedFromVersionId: string | null;
}

export interface BindProjectExternalWorkInput {
  projectId: string;
  profileId: string;
  externalWorkId: string;
  externalWorkSlug?: string | null;
  externalWorkTitle?: string | null;
  editorialStatus?: string | null;
  projectVersionId?: string | null;
  externalVersionId?: string | null;
}

export interface PushExternalVersionInput {
  projectId: string;
  projectVersionId: string;
  profileId: string;
  noteScope?: ExternalNoteScope;
  allowCreateDraftWork?: boolean;
  draftTitleCn?: string | null;
  draftTitleOriginal?: string | null;
  forceNewRevision?: boolean;
}

export interface ExternalVersionPushPreview {
  svVersionId: string;
  payload: Record<string, unknown>;
  sanitizationWarnings: string[];
  contentFingerprint: string;
  isReplay: boolean;
  nextRevision: number;
  willCreateDraftWork: boolean;
  boundWork: ProjectExternalBinding | null;
}

export interface ExternalVersionPushResult {
  svVersionId: string;
  workId: string;
  workSlug: string | null;
  versionHistoryId: string | null;
  redirectedFromVersionId: string | null;
  svRevision: number;
  adoptedRevision: number | null;
  status: string;
  createdDraftWork: boolean;
}

export const externalConnectorApi = {
  listProfiles: () =>
    invoke<ExternalConnectorProfile[]>("list_external_connector_profiles"),

  upsertProfile: (input: UpsertExternalConnectorProfileInput) =>
    invoke<ExternalConnectorProfile>("upsert_external_connector_profile", {
      input: {
        id: input.id ?? null,
        name: input.name,
        environmentLabel: input.environmentLabel ?? "custom",
        baseUrl: input.baseUrl,
        token: input.token ?? null,
        enabled: input.enabled ?? true,
        isDefault: input.isDefault ?? false,
      },
    }),

  deleteProfile: (profileId: string) =>
    invoke<void>("delete_external_connector_profile", { profileId }),

  testProfile: (profileId: string) =>
    invoke<ExternalConnectorHealth>("test_external_connector_profile", { profileId }),

  getProjectSyncOverview: (projectId: string, profileId: string) =>
    invoke<ProjectExternalSyncOverview>("get_project_external_sync_overview", {
      projectId,
      profileId,
    }),

  matchWork: (input: MatchExternalWorkInput) =>
    invoke<ExternalWorkMatchResult>("match_external_work", {
      input: {
        profileId: input.profileId,
        workId: input.workId ?? null,
        slug: input.slug ?? null,
        title: input.title ?? null,
        versionId: input.versionId ?? null,
      },
    }),

  bindProjectWork: (input: BindProjectExternalWorkInput) =>
    invoke<ProjectExternalBinding>("bind_project_external_work", {
      input: {
        projectId: input.projectId,
        profileId: input.profileId,
        externalWorkId: input.externalWorkId,
        externalWorkSlug: input.externalWorkSlug ?? null,
        externalWorkTitle: input.externalWorkTitle ?? null,
        editorialStatus: input.editorialStatus ?? null,
        projectVersionId: input.projectVersionId ?? null,
        externalVersionId: input.externalVersionId ?? null,
      },
    }),

  unbindProjectWork: (projectId: string, profileId: string) =>
    invoke<void>("unbind_project_external_work", { projectId, profileId }),

  previewVersionPush: (input: PushExternalVersionInput) =>
    invoke<ExternalVersionPushPreview>("preview_external_version_push", {
      input: {
        projectId: input.projectId,
        projectVersionId: input.projectVersionId,
        profileId: input.profileId,
        noteScope: input.noteScope ?? "version",
        allowCreateDraftWork: input.allowCreateDraftWork ?? false,
        draftTitleCn: input.draftTitleCn ?? null,
        draftTitleOriginal: input.draftTitleOriginal ?? null,
        forceNewRevision: input.forceNewRevision ?? false,
      },
    }),

  pushVersion: (input: PushExternalVersionInput) =>
    invoke<ExternalVersionPushResult>("push_external_version", {
      input: {
        projectId: input.projectId,
        projectVersionId: input.projectVersionId,
        profileId: input.profileId,
        noteScope: input.noteScope ?? "version",
        allowCreateDraftWork: input.allowCreateDraftWork ?? false,
        draftTitleCn: input.draftTitleCn ?? null,
        draftTitleOriginal: input.draftTitleOriginal ?? null,
        forceNewRevision: input.forceNewRevision ?? false,
      },
    }),
};

export function externalPushStatusLabel(status: ExternalPushStatus | null): string {
  switch (status) {
    case "created":
      return "已创建收件";
    case "updated":
      return "已更新收件";
    case "idempotent":
      return "幂等一致";
    case "pending":
      return "待确认";
    case "conflict":
      return "修订冲突";
    case "unauthorized":
      return "令牌失效";
    case "error":
      return "推送失败";
    default:
      return "未推送";
  }
}

export function externalEnvironmentBadge(label: string): { text: string; tone: "prod" | "test" | "neutral" } {
  const lower = label.trim().toLowerCase();
  if (lower === "prod" || lower === "production" || lower === "生产") {
    return { text: label || "prod", tone: "prod" };
  }
  if (lower === "test" || lower === "staging" || lower === "dev" || lower === "测试") {
    return { text: label || "test", tone: "test" };
  }
  return { text: label || "custom", tone: "neutral" };
}
