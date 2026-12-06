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

export type VersionLabelSource = "manual" | "directory" | "script_version";
export type DialogueCountSource = "bridge" | "static_estimate" | "manual";
export type ProjectVersionStatus = "active" | "archived";
export type InstallationStatus = "present" | "removed";
export type MetricsInclusion = "auto" | "included" | "excluded";

export interface ProjectVersion {
  id: string;
  projectId: string;
  versionLabel: string;
  normalizedKey: string;
  labelSource: VersionLabelSource;
  scriptVersion: string | null;
  dialogueCount: number | null;
  dialogueCountSource: DialogueCountSource | null;
  sourceDirectoryName: string | null;
  status: ProjectVersionStatus;
  isActive: boolean;
  sortOrder: number;
  createdAt: string;
  updatedAt: string;
}

export interface ProjectVersionSummary {
  version: ProjectVersion;
  totalCaptureCount: number;
  archivedCaptureCount: number;
  personCaptureCount: number;
  sceneCaptureCount: number;
  privateCaptureCount: number;
  unclassifiedCaptureCount: number;
  unarchivedCaptureCount: number;
  archivedBytes: number;
  archivedBytesKnownCount: number;
  installationCount: number;
  presentInstallationCount: number;
  includedMetricsInstallationCount: number;
  includedMetricsMeasuredCount: number;
  hasNoteContent: boolean;
  hasUnsyncedNote: boolean;
  noteRemotePath: string | null;
  playSessionCount: number;
  totalRawPlaySeconds: number;
  totalIdleDeductionSeconds: number;
  totalEffectivePlaySeconds: number;
  activePlaySessionId: string | null;
}

export interface ProjectVersionInstallation {
  id: string;
  projectId: string;
  projectVersionId: string | null;
  installDirectory: string;
  directoryName: string;
  engineIntegrationId: string | null;
  status: InstallationStatus;
  removedAt: string | null;
  detectedScriptVersion: string | null;
  detectedDialogueCount: number | null;
  detectedDialogueSource: "bridge" | "static_estimate" | null;
  metricsDetectedAt: string | null;
  metricsInclusion: MetricsInclusion;
  createdAt: string;
  updatedAt: string;
}

export interface ProjectVersionInstallationView {
  installation: ProjectVersionInstallation;
  directoryExists: boolean;
  engine: string | null;
  engineVersion: string | null;
  bridgeVersion: string | null;
  versionLabel: string | null;
  detectedScriptVersion: string | null;
  detectedDialogueCount: number | null;
  detectedDialogueSource: "bridge" | "static_estimate" | null;
  metricsDetectedAt: string | null;
}

export interface ProjectVersionOverview {
  projectId: string;
  activeVersionId: string | null;
  totalVersionCount: number;
  totalArchivedCaptureCount: number;
  totalArchivedBytes: number;
  unassignedCaptureCount: number;
  unassignedArchivedCaptureCount: number;
  unassignedArchivedBytes: number;
  totalRawPlaySeconds: number;
  totalIdleDeductionSeconds: number;
  totalEffectivePlaySeconds: number;
  unassignedPlaySessionCount: number;
  unassignedEffectivePlaySeconds: number;
  activePlaySessionId: string | null;
  versions: ProjectVersionSummary[];
  installations: ProjectVersionInstallationView[];
  dialogueTotalVersionIds: string[] | null;
}

export interface BlockingCaptureSummary {
  id: string;
  sourcePath: string;
  status: string;
  classification: string;
  destinationFileState: string;
}

export interface InstallationRemovalPreflight {
  installationId: string;
  installDirectory: string;
  canRemoveSafely: boolean;
  archiveDestinationNested: boolean;
  blockingReasons: string[];
  warnings: string[];
  unregisteredScreenshotCount: number;
  unregisteredScreenshotSamples: string[];
  unarchivedCaptureItems: BlockingCaptureSummary[];
  inProgressCaptureItems: BlockingCaptureSummary[];
  archivedCaptureCount: number;
}

export interface RemoveInstallationResult {
  installation: ProjectVersionInstallation;
  bridgeUninstalled: boolean;
  removedBridgeFiles: string[];
  keptBridgeFiles: string[];
  removedSourceDirectories: string[];
}

export interface CreateProjectVersionInput {
  projectId: string;
  versionLabel: string;
  labelSource?: VersionLabelSource;
  scriptVersion?: string | null;
  dialogueCount?: number | null;
  dialogueCountSource?: DialogueCountSource | null;
  sourceDirectoryName?: string | null;
  sortOrder?: number;
  setActive?: boolean;
  replaceDialogueTotalVersionIds?: string[];
}

export interface UpdateProjectVersionInput {
  projectId: string;
  versionId: string;
  versionLabel?: string;
  scriptVersion?: string | null;
  dialogueCount?: number | null;
  dialogueCountSource?: DialogueCountSource | null;
  sourceDirectoryName?: string | null;
  status?: ProjectVersionStatus;
  sortOrder?: number;
}

export interface BindVersionInstallationInput {
  projectId: string;
  projectVersionId: string | null;
  engineIntegrationId?: string | null;
  installDirectory?: string | null;
  addCaptureSource?: boolean;
}

export interface RemoveInstallationInput {
  projectId: string;
  installationId: string;
  force?: boolean;
  uninstallBridge?: boolean;
  removeCaptureSource?: boolean;
}

export interface SetInstallationMetricsInclusionInput {
  projectId: string;
  projectVersionId: string;
  mode: "exclusive" | "set" | "include_all";
  installationId?: string | null;
  inclusion?: MetricsInclusion | null;
}

export type VersionSuggestionConfidence = "high" | "medium" | "low" | "none";

export interface SuggestVersionLabelInput {
  directoryName?: string | null;
  scriptVersion?: string | null;
}

export interface VersionLabelSuggestion {
  suggestedLabel: string | null;
  labelSource: VersionLabelSource | null;
  confidence: VersionSuggestionConfidence;
  conflict: boolean;
  directoryCandidate: string | null;
  scriptCandidate: string | null;
}

export interface ScanInstallationMetricsInput {
  projectId: string;
  installationId: string;
  forceStatic?: boolean;
}

export interface InstallationMetricsResult {
  installationId: string;
  projectVersionId: string | null;
  scriptVersion: string | null;
  dialogueCount: number | null;
  dialogueCountSource: "bridge" | "static_estimate" | null;
  rpaArchivePresent: boolean;
  scannedRpyFiles: number;
  message: string | null;
}

export const versionApi = {
  getOverview: (projectId: string) =>
    invoke<ProjectVersionOverview>("get_project_version_overview", {
      input: { projectId },
    }),

  createVersion: (input: CreateProjectVersionInput) =>
    invoke<ProjectVersion>("create_project_version", { input }),

  setDialogueTotal: (projectId: string, versionIds: string[] | null) =>
    invoke<void>("set_project_dialogue_total", { input: { projectId, versionIds } }),

  updateVersion: (input: UpdateProjectVersionInput) =>
    invoke<ProjectVersion>("update_project_version", { input }),

  setActiveVersion: (projectId: string, versionId: string | null) =>
    invoke<void>("set_active_project_version", {
      input: { projectId, versionId },
    }),

  deleteVersion: (
    projectId: string,
    versionId: string,
    confirmDiscardUnsyncedNote = false,
    confirmDialogueTotalChange = false,
  ) =>
    invoke<void>("delete_project_version", {
      input: { projectId, versionId, confirmDiscardUnsyncedNote, confirmDialogueTotalChange },
    }),

  bindInstallation: (input: BindVersionInstallationInput) =>
    invoke<ProjectVersionInstallation>("bind_project_version_installation", {
      input: {
        projectId: input.projectId,
        projectVersionId: input.projectVersionId,
        engineIntegrationId: input.engineIntegrationId ?? null,
        installDirectory: input.installDirectory ?? null,
        addCaptureSource: input.addCaptureSource ?? false,
      },
    }),

  preflightRemoveInstallation: (projectId: string, installationId: string) =>
    invoke<InstallationRemovalPreflight>("preflight_remove_project_version_installation", {
      input: { projectId, installationId },
    }),

  removeInstallation: (input: RemoveInstallationInput) =>
    invoke<RemoveInstallationResult>("remove_project_version_installation", {
      input: {
        projectId: input.projectId,
        installationId: input.installationId,
        force: input.force ?? false,
        uninstallBridge: input.uninstallBridge ?? false,
        removeCaptureSource: input.removeCaptureSource ?? true,
      },
    }),

  setInstallationMetricsInclusion: (input: SetInstallationMetricsInclusionInput) =>
    invoke<ProjectVersion>("set_version_installation_metrics_inclusion", {
      input: {
        projectId: input.projectId,
        projectVersionId: input.projectVersionId,
        mode: input.mode,
        installationId: input.installationId ?? null,
        inclusion: input.inclusion ?? null,
      },
    }),

  assignCapturesVersion: (
    projectId: string,
    projectVersionId: string | null,
    captureItemIds: string[],
  ) =>
    invoke<number>("assign_captures_version", {
      input: { projectId, projectVersionId, captureItemIds },
    }),

  assignUnassignedCapturesVersion: (projectId: string, projectVersionId: string) =>
    invoke<number>("assign_unassigned_captures_version", {
      input: { projectId, projectVersionId },
    }),

  suggestVersionLabel: (input: SuggestVersionLabelInput) =>
    invoke<VersionLabelSuggestion>("suggest_project_version_label", {
      input: {
        directoryName: input.directoryName ?? null,
        scriptVersion: input.scriptVersion ?? null,
      },
    }),

  scanInstallationStaticMetrics: (input: ScanInstallationMetricsInput) =>
    invoke<InstallationMetricsResult>("scan_installation_static_metrics", {
      input: {
        projectId: input.projectId,
        installationId: input.installationId,
        forceStatic: input.forceStatic ?? false,
      },
    }),
};

export function formatArchiveBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  const precision = index === 0 ? 0 : value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(precision)} ${units[index]}`;
}

export function dialogueSourceLabel(source: DialogueCountSource | null): string {
  switch (source) {
    case "bridge":
      return "Bridge 实测";
    case "static_estimate":
      return "静态估算";
    case "manual":
      return "手动填写";
    default:
      return "未知";
  }
}
