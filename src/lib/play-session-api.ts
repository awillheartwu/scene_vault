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

export type PlaySessionSource = "process_launch" | "manual";
export type PlaySessionTrackingMode = "job_object" | "process_tree" | "child_wait" | "manual";
export type PlaySessionStatus = "running" | "completed" | "recovered";

export interface PlaySession {
  id: string;
  projectId: string;
  projectVersionId: string | null;
  installationId: string | null;
  startedAt: string;
  startedAtKnown: boolean;
  endedAt: string | null;
  checkpointAt: string;
  rawDurationSeconds: number;
  idleDeductionSeconds: number;
  autoIdleSeconds: number;
  idleManuallyEdited: boolean;
  effectiveDurationSeconds: number;
  source: PlaySessionSource;
  trackingMode: PlaySessionTrackingMode;
  status: PlaySessionStatus;
  rootPid: number | null;
  executableName: string | null;
  note: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface PlaySessionUpdatedEvent {
  projectId: string;
  projectVersionId: string | null;
  sessionId: string;
  status: PlaySessionStatus;
}

export interface ListPlaySessionsInput {
  projectId: string;
  projectVersionId?: string | null;
  unassignedOnly?: boolean;
  limit?: number;
}

export interface PlayHistoryEntry {
  id: string;
  projectId: string;
  projectName: string;
  versionLabel: string | null;
  startedAt: string;
  startedAtKnown: boolean;
  effectiveDurationSeconds: number;
  source: PlaySessionSource;
  status: PlaySessionStatus;
  note: string | null;
}

interface PlayHistoryPage {
  entries: PlayHistoryEntry[];
  total: number;
}

export interface PlayActivityBucket {
  effectiveSeconds: number;
  estimated: boolean;
  segments?: { projectId: string | null; effectiveSeconds: number }[];
}

export interface PlayActivityProject {
  projectId: string;
  projectName: string;
  effectiveSeconds: number;
}

export interface PlayActivitySpan extends PlayActivityProject {
  id: string;
  versionLabel: string | null;
  startMs: number;
  endMs: number;
  status: PlaySessionStatus;
  estimated: boolean;
}

export interface PlayActivity {
  buckets: PlayActivityBucket[];
  projects: PlayActivityProject[];
  timeline: PlayActivitySpan[];
  sessionCount: number;
  unknownCount: number;
  unknownSeconds: number;
}

export interface UpdatePlaySessionIdleInput {
  projectId: string;
  sessionId: string;
  idleDeductionSeconds: number;
  note?: string | null;
}

export interface CreateManualPlaySessionInput {
  projectId: string;
  projectVersionId?: string | null;
  durationSeconds: number;
  idleDeductionSeconds?: number;
  startedAt?: string | null;
  note?: string | null;
}

export const playSessionApi = {
  getActivity: (input: { projectId: string | null; boundariesMs: number[]; includeProjectBreakdown?: boolean }) =>
    invoke<PlayActivity>("get_play_activity", { input }),

  listHistory: (input: { projectId: string | null; limit: number; offset: number }) =>
    invoke<PlayHistoryPage>("list_play_history", { input }),

  listSessions: (input: ListPlaySessionsInput) =>
    invoke<PlaySession[]>("list_play_sessions", {
      input: {
        projectId: input.projectId,
        projectVersionId: input.projectVersionId ?? null,
        unassignedOnly: input.unassignedOnly ?? false,
        ...(input.limit !== undefined ? { limit: input.limit } : {}),
      },
    }),

  updateIdle: (input: UpdatePlaySessionIdleInput) =>
    invoke<PlaySession>("update_play_session_idle", {
      input: {
        projectId: input.projectId,
        sessionId: input.sessionId,
        idleDeductionSeconds: input.idleDeductionSeconds,
        ...(input.note !== undefined ? { note: input.note } : {}),
      },
    }),

  createManual: (input: CreateManualPlaySessionInput) =>
    invoke<PlaySession>("create_manual_play_session", {
      input: {
        projectId: input.projectId,
        projectVersionId: input.projectVersionId ?? null,
        durationSeconds: input.durationSeconds,
        idleDeductionSeconds: input.idleDeductionSeconds ?? 0,
        startedAt: input.startedAt ?? null,
        note: input.note ?? null,
      },
    }),

  assignVersion: (
    projectId: string,
    sessionId: string,
    projectVersionId: string | null,
  ) =>
    invoke<PlaySession>("assign_play_session_version", {
      input: { projectId, sessionId, projectVersionId },
    }),

  stopTracking: (projectId: string, sessionId: string) =>
    invoke<PlaySession>("stop_play_session_tracking", {
      input: { projectId, sessionId },
    }),

  deleteSession: (projectId: string, sessionId: string) =>
    invoke<void>("delete_play_session", {
      input: { projectId, sessionId },
    }),
};

export function formatPlayDuration(seconds: number): string {
  const safe = Math.max(0, Math.floor(Number.isFinite(seconds) ? seconds : 0));
  if (safe === 0) return "0 分钟";
  if (safe < 60) return `${safe} 秒`;
  const totalMinutes = Math.floor(safe / 60);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  if (hours === 0) return `${minutes} 分钟`;
  if (minutes === 0) return `${hours} 小时`;
  return `${hours} 小时 ${minutes} 分钟`;
}

export function formatPlayDurationShort(seconds: number): string {
  const safe = Math.max(0, Math.floor(Number.isFinite(seconds) ? seconds : 0));
  if (safe < 60) return `${safe}s`;
  const totalMinutes = Math.floor(safe / 60);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  if (hours === 0) return `${minutes}m`;
  if (minutes === 0) return `${hours}h`;
  return `${hours}h ${minutes}m`;
}

export function playSessionStatusLabel(status: PlaySessionStatus): string {
  switch (status) {
    case "running":
      return "计时中";
    case "recovered":
      return "异常恢复";
    default:
      return "已完成";
  }
}

export function playSessionModeLabel(mode: PlaySessionTrackingMode): string {
  switch (mode) {
    case "job_object":
      return "进程组追踪";
    case "process_tree":
      return "进程树追踪";
    case "child_wait":
      return "子进程追踪";
    case "manual":
      return "手动补录";
    default:
      return mode;
  }
}
