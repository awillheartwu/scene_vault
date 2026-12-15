<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { onBeforeRouteLeave, useRoute, useRouter } from "vue-router";
import {
  Archive,
  CheckCircle2,
  Clock,
  FileSearch,
  FolderOpen,
  FolderPlus,
  Images,
  Layers,
  Link2,
  Link2Off,
  MessageSquare,
  Pencil,
  Plus,
  RefreshCw,
  ShieldAlert,
  SlidersHorizontal,
  Trash2,
} from "@lucide/vue";
import PageHeader from "@/components/layout/PageHeader.vue";
import NoteEditorPanel from "@/components/notes/NoteEditorPanel.vue";
import ProjectSelect from "@/components/project/ProjectSelect.vue";
import ExternalSyncPanel from "@/components/version/ExternalSyncPanel.vue";
import ProjectExternalBindingPanel from "@/components/version/ProjectExternalBindingPanel.vue";
import DialogueTotalDialog from "@/components/version/DialogueTotalDialog.vue";
import { externalConnectorApi, externalVersionWork, type ProjectExternalSyncOverview } from "@/lib/external-connector-api";
import InstallationRemovalDialog from "@/components/version/InstallationRemovalDialog.vue";
import PlaySessionPanel from "@/components/version/PlaySessionPanel.vue";
import VersionEditDialog from "@/components/version/VersionEditDialog.vue";
import { useProjectEngineBadges } from "@/composables/useProjectEngineBadges";
import {
  captureApi,
  engineApi,
  pickDirectory,
  revealPath,
  type Project,
  type ProjectSourceDirectory,
} from "@/lib/capture-api";
import {
  formatPlayDuration,
  formatPlayDurationShort,
} from "@/lib/play-session-api";
import { toast } from "@/lib/toast";
import {
  dialogueSourceLabel,
  formatArchiveBytes,
  versionApi,
  type ProjectVersion,
  type ProjectVersionInstallationView,
  type ProjectVersionOverview,
  type ProjectVersionSummary,
  type RemoveInstallationResult,
} from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";
import { CURRENT_PROJECT_KEY, syncCurrentProject } from "@/lib/current-project";

const route = useRoute();
const router = useRouter();
const { engineVersions, refreshEngineBadges } = useProjectEngineBadges();

const projects = ref<Project[]>([]);
const projectId = ref("");
syncCurrentProject(projectId, projects);
const overview = ref<ProjectVersionOverview | null>(null);
const sourceDirs = ref<ProjectSourceDirectory[]>([]);
const selectedVersionId = ref<string | null>(null);
const loading = ref(false);
const busy = ref(false);
const errorMessage = ref("");

const editDialogOpen = ref(false);
const dialogueDialogOpen = ref(false);
const dialogueSaving = ref(false);
const dialogueExternalOverview = ref<ProjectExternalSyncOverview | null>(null);
const preferredConnectorProfileId = ref("");
const editTarget = ref<ProjectVersion | null>(null);
const editPrefill = ref<{
  versionLabel?: string | null;
  sourceDirectoryName?: string | null;
  scriptVersion?: string | null;
  setActive?: boolean;
} | null>(null);
const splitInstallationTarget = ref<ProjectVersionInstallationView | null>(null);
const removalDialogOpen = ref(false);
const removalTarget = ref<ProjectVersionInstallationView | null>(null);
const scanningInstallationId = ref<string | null>(null);
const unassignedTargetVersionId = ref("");
const noteEditorRef = ref<InstanceType<typeof NoteEditorPanel> | null>(null);

onBeforeRouteLeave(async () => (await noteEditorRef.value?.confirmLeaveScope()) !== false);

const intentionalUnassignedSelection = ref(false);

let loadRequest = 0;

async function selectVersion(nextVersionId: string | null) {
  if (nextVersionId === selectedVersionId.value) {
    if (nextVersionId === null) intentionalUnassignedSelection.value = true;
    return;
  }
  const canLeave = await noteEditorRef.value?.confirmLeaveScope();
  if (canLeave === false) return;
  intentionalUnassignedSelection.value = nextVersionId === null;
  selectedVersionId.value = nextVersionId;
}

async function onSelectProject(nextProjectId: string) {
  if (nextProjectId === projectId.value) return;
  const canLeave = await noteEditorRef.value?.confirmLeaveScope();
  if (canLeave === false) return;
  intentionalUnassignedSelection.value = false;
  projectId.value = nextProjectId;
}

const selectedSummary = computed<ProjectVersionSummary | null>(() => {
  if (!overview.value) return null;
  if (selectedVersionId.value === null) return null;
  return (
    overview.value.versions.find((entry) => entry.version.id === selectedVersionId.value) ??
    null
  );
});

const presentInstallations = computed(() =>
  (overview.value?.installations ?? []).filter(
    (entry) => entry.installation.status === "present",
  ),
);

const removedInstallations = computed(() =>
  (overview.value?.installations ?? []).filter(
    (entry) => entry.installation.status === "removed",
  ),
);

const selectedInstallations = computed(() => {
  if (!selectedSummary.value) return [];
  const versionId = selectedSummary.value.version.id;
  return (overview.value?.installations ?? []).filter(
    (entry) => entry.installation.projectVersionId === versionId,
  );
});

const selectedPresentInstallations = computed(() =>
  selectedInstallations.value.filter((entry) => entry.installation.status === "present"),
);

const selectedIncludedInstallations = computed(() =>
  selectedPresentInstallations.value.filter(
    (entry) => entry.installation.metricsInclusion === "included",
  ),
);

const selectedInstallationMetricsConflict = computed(() => {
  const present = selectedPresentInstallations.value;
  if (present.length < 2) return null;
  // Once the user has explicitly resolved every present installation (no `auto` left), hide the prompt.
  const hasUnresolved = present.some(
    (entry) => entry.installation.metricsInclusion === "auto",
  );
  if (!hasUnresolved) return null;
  const scripts = Array.from(
    new Set(
      present
        .map((entry) => entry.detectedScriptVersion?.trim() || "")
        .filter((value) => value.length > 0),
    ),
  );
  const dialogues = Array.from(
    new Set(
      present
        .map((entry) => entry.detectedDialogueCount)
        .filter((value): value is number => value !== null),
    ),
  );
  const kind: "different_or_seasons" | "same_version_variants" | "unknown" =
    scripts.length > 1
      ? "different_or_seasons"
      : scripts.length === 1
        ? "same_version_variants"
        : "unknown";
  return {
    kind,
    scriptMismatch: scripts.length > 1,
    dialogueMismatch: dialogues.length > 1,
    scripts,
    dialogues,
  };
});

const unboundPresentInstallations = computed(() =>
  presentInstallations.value.filter(
    (entry) => entry.installation.projectVersionId === null,
  ),
);

const activeVersion = computed(() => {
  const current = overview.value;
  return current?.versions.find((entry) => entry.version.id === current.activeVersionId)?.version ?? null;
});

const versionList = computed<ProjectVersion[]>(() =>
  (overview.value?.versions ?? []).map((entry) => entry.version),
);
const dialogueTotalIds = computed(() => overview.value?.dialogueTotalVersionIds ?? null);
const dialogueCurrentVersion = computed(
  () => selectedSummary.value?.version ?? activeVersion.value ?? null,
);
const dialogueRepresentatives = computed(() =>
  versionList.value.filter((version) => dialogueTotalIds.value?.includes(version.id)),
);
const dialogueTotalCount = computed(() =>
  dialogueRepresentatives.value.reduce((sum, version) => sum + (version.dialogueCount ?? 0), 0),
);
const dialogueMissingRepresentatives = computed(() =>
  dialogueRepresentatives.value.filter((version) => version.dialogueCount === null),
);
const dialogueWorks = computed(() => {
  const external = dialogueExternalOverview.value;
  if (!external || external.projectId !== projectId.value) return {};
  const syncByVersion = new Map(external.versions.map((row) => [row.projectVersionId, row]));
  const works: Record<string, { id: string; label: string }> = {};
  for (const version of versionList.value) {
    const work = externalVersionWork(syncByVersion.get(version.id), external.boundWork);
    if (work) works[version.id] = work;
  }
  return works;
});
const dialogueTileTooltip = computed(() => {
  const current = dialogueCurrentVersion.value;
  if (dialogueTotalIds.value === null) {
    return current
      ? `当前版本「${current.versionLabel}」：${current.dialogueCount === null ? "尚未测量" : `${current.dialogueCount.toLocaleString()} 条`}`
      : "未设当前版本";
  }
  const lines = [
    `当前发行包（${current?.versionLabel ?? "未选"}）：${current?.dialogueCount !== null && current?.dialogueCount !== undefined ? `${current.dialogueCount.toLocaleString()} 条` : "尚未测量"}`,
    `已选合计${dialogueMissingRepresentatives.value.length ? "（已知小计）" : ""}：${dialogueTotalCount.value.toLocaleString()} 条（${dialogueRepresentatives.value.length} 个代表包）`,
  ];
  const bound = new Map<string, { label: string; total: number }>();
  let unboundTotal = 0;
  let unboundCount = 0;
  for (const version of dialogueRepresentatives.value) {
    const work = dialogueWorks.value[version.id];
    if (work) {
      const entry = bound.get(work.id) ?? { label: work.label, total: 0 };
      entry.total += version.dialogueCount ?? 0;
      bound.set(work.id, entry);
    } else {
      unboundTotal += version.dialogueCount ?? 0;
      unboundCount += 1;
    }
  }
  const groupEntries = [...bound.values()];
  if (unboundCount) groupEntries.push({ label: "未绑定作品", total: unboundTotal });
  if (groupEntries.length > 1) {
    lines.push(`按作品：${groupEntries.map((item) => `${item.label} ${item.total.toLocaleString()} 条`).join(" / ")}`);
  }
  if (dialogueMissingRepresentatives.value.length) {
    lines.push(`未测版本：${dialogueMissingRepresentatives.value.map((version) => version.versionLabel).join("、")}`);
  }
  return lines.join("\n");
});

// Load connector overview when the dialog opens or when total is shown without a selected version.
watch(
  () => ((dialogueTotalIds.value !== null || dialogueDialogOpen.value) && !selectedSummary.value ? projectId.value : ""),
  async (id, _, onCleanup) => {
    if (!id || dialogueExternalOverview.value?.projectId === id) return;
    let active = true;
    onCleanup(() => { active = false; });
    try {
      const profiles = await externalConnectorApi.listProfiles();
      const profile = profiles.find((item) => item.enabled && item.isDefault)
        ?? profiles.find((item) => item.enabled) ?? profiles.find((item) => item.isDefault) ?? profiles[0];
      if (!active || !profile) return;
      const external = await externalConnectorApi.getProjectSyncOverview(id, profile.id);
      if (active) dialogueExternalOverview.value = external;
    } catch {
      // Connector availability does not affect local counts or saved selections.
    }
  },
);

const currentProjectName = computed(
  () => projects.value.find((project) => project.id === projectId.value)?.name ?? "",
);

async function initialize() {
  void refreshEngineBadges();
  loading.value = true;
  errorMessage.value = "";
  try {
    projects.value = await captureApi.listProjects();
    const queryProjectId =
      typeof route.query.projectId === "string" ? route.query.projectId : null;
    const savedProjectId = localStorage.getItem(CURRENT_PROJECT_KEY);
    if (queryProjectId && projects.value.some((project) => project.id === queryProjectId)) {
      projectId.value = queryProjectId;
    } else if (savedProjectId && projects.value.some((project) => project.id === savedProjectId)) {
      projectId.value = savedProjectId;
    } else {
      projectId.value = projects.value[0]?.id ?? "";
    }
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    if (!projectId.value) loading.value = false;
  }
}

function normalizeDirPath(value: string): string {
  return value.trim().replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
}

function captureSourceState(installDirectory: string): "enabled" | "paused" | "none" {
  const target = normalizeDirPath(installDirectory);
  const match = sourceDirs.value.find(
    (dir) => normalizeDirPath(dir.directory) === target,
  );
  if (!match) return "none";
  return match.enabled ? "enabled" : "paused";
}

async function detectAndInstallBridgeIfRenpy(
  project: string,
  directory: string,
): Promise<{ installed: boolean; warning: string | null; error: string | null }> {
  let detection;
  try {
    detection = await engineApi.detectEngine(directory);
  } catch {
    // Non-Ren'Py directory or inaccessible game subfolder: silently skip bridge install.
    return { installed: false, warning: null, error: null };
  }
  try {
    const existing = await engineApi.getProjectIntegration(project).catch(() => []);
    const alreadyInstalled = existing.some(
      (view) =>
        normalizeDirPath(view.integration.gameDirectory) ===
        normalizeDirPath(detection.gameDirectory),
    );
    if (alreadyInstalled) {
      return { installed: false, warning: null, error: null };
    }
    const view = await engineApi.installBridge(project, detection.engineRoot);
    void refreshEngineBadges();
    return { installed: true, warning: view.warning ?? null, error: null };
  } catch (error) {
    return { installed: false, warning: null, error: describeError(error) };
  }
}

async function addInstallationToCaptureSources(entry: ProjectVersionInstallationView) {
  if (!projectId.value || busy.value) return;
  const current = projectId.value;
  busy.value = true;
  try {
    await captureApi.addSourceDirectory(current, entry.installation.installDirectory);
    const bridge = entry.installation.engineIntegrationId
      ? { installed: false, warning: null, error: null }
      : await detectAndInstallBridgeIfRenpy(current, entry.installation.installDirectory);
    if (bridge.installed) {
      toast.success(
        `已将「${entry.installation.directoryName}」加入截图来源并自动安装 Ren'Py 插件（启动游戏时可直接选择）`,
      );
    } else if (bridge.error) {
      toast.success(`已将「${entry.installation.directoryName}」加入捕获页截图来源，下次开始会话生效`);
      toast.error(`检测到 Ren'Py 目录，但自动安装 Bridge 插件失败：${bridge.error}`);
    } else {
      toast.success(`已将「${entry.installation.directoryName}」加入捕获页截图来源，下次开始会话生效`);
    }
    if (bridge.warning) toast.info(bridge.warning);
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function refreshOverview(preserveNullSelection = false) {
  const request = ++loadRequest;
  if (!projectId.value) {
    overview.value = null;
    sourceDirs.value = [];
    selectedVersionId.value = null;
    return;
  }
  loading.value = true;
  errorMessage.value = "";
  try {
    const [next, nextSources] = await Promise.all([
      versionApi.getOverview(projectId.value),
      captureApi.listSourceDirectories(projectId.value).catch(() => []),
    ]);
    if (request !== loadRequest || next.projectId !== projectId.value) return;
    overview.value = next;
    sourceDirs.value = nextSources;
    if (
      !unassignedTargetVersionId.value ||
      !next.versions.some((entry) => entry.version.id === unassignedTargetVersionId.value)
    ) {
      unassignedTargetVersionId.value =
        next.activeVersionId ?? next.versions[0]?.version.id ?? "";
    }
    if (
      selectedVersionId.value &&
      next.versions.some((entry) => entry.version.id === selectedVersionId.value)
    ) {
      return;
    }
    if (
      selectedVersionId.value === null &&
      (preserveNullSelection || intentionalUnassignedSelection.value)
    ) {
      return;
    }
    selectedVersionId.value = next.activeVersionId ?? next.versions[0]?.version.id ?? null;
  } catch (error) {
    if (request === loadRequest) errorMessage.value = describeError(error);
  } finally {
    if (request === loadRequest) loading.value = false;
  }
}

async function loadOverview() {
  await refreshOverview(false);
}

function openCreateDialog() {
  editTarget.value = null;
  editPrefill.value = null;
  splitInstallationTarget.value = null;
  editDialogOpen.value = true;
}

function openDialogueConfig() {
  if (overview.value?.projectId !== projectId.value) return;
  dialogueDialogOpen.value = true;
}

async function saveDialogueTotal(ids: string[] | null) {
  const targetProjectId = projectId.value;
  if (overview.value?.projectId !== targetProjectId || dialogueSaving.value) return;
  dialogueSaving.value = true;
  try {
    await versionApi.setDialogueTotal(targetProjectId, ids);
    dialogueDialogOpen.value = false;
    if (projectId.value === targetProjectId) await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    dialogueSaving.value = false;
  }
}

function openEditDialog(version: ProjectVersion) {
  editTarget.value = version;
  editPrefill.value = null;
  splitInstallationTarget.value = null;
  editDialogOpen.value = true;
}

function openSplitVersionDialog(entry: ProjectVersionInstallationView) {
  editTarget.value = null;
  splitInstallationTarget.value = entry;
  editPrefill.value = {
    sourceDirectoryName: entry.installation.directoryName,
    scriptVersion: entry.detectedScriptVersion,
    versionLabel: entry.detectedScriptVersion ?? null,
    setActive: false,
  };
  editDialogOpen.value = true;
}

async function onVersionSaved(version: ProjectVersion) {
  const splitTarget = splitInstallationTarget.value;
  splitInstallationTarget.value = null;
  editPrefill.value = null;
  if (splitTarget && projectId.value) {
    try {
      await versionApi.bindInstallation({
        projectId: projectId.value,
        projectVersionId: version.id,
        engineIntegrationId: splitTarget.installation.engineIntegrationId,
        installDirectory: splitTarget.installation.engineIntegrationId
          ? null
          : splitTarget.installation.installDirectory,
      });
      toast.success(
        `已拆分为新版本「${version.versionLabel}」并改绑「${splitTarget.installation.directoryName}」`,
      );
    } catch (error) {
      toast.error(`版本已创建，但改绑安装目录失败：${describeError(error)}`);
    }
  } else {
    toast.success(
      editTarget.value
        ? `已更新版本「${version.versionLabel}」`
        : `已创建版本「${version.versionLabel}」`,
    );
  }
  await refreshOverview(true);
  await selectVersion(version.id);
}

async function setActive(versionId: string | null) {
  if (!projectId.value) return;
  busy.value = true;
  try {
    await versionApi.setActiveVersion(projectId.value, versionId);
    toast.success(versionId ? "已切换为当前活跃版本" : "已取消当前活跃版本");
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function toggleArchiveStatus(version: ProjectVersion) {
  if (!projectId.value) return;
  busy.value = true;
  try {
    const nextStatus = version.status === "archived" ? "active" : "archived";
    await versionApi.updateVersion({
      projectId: projectId.value,
      versionId: version.id,
      status: nextStatus,
    });
    toast.success(nextStatus === "archived" ? "已标为只读归档保留" : "已恢复为正常使用");
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function deleteVersion(summary: ProjectVersionSummary) {
  if (!projectId.value) return;
  const editor = noteEditorRef.value;
  const editingThisVersion = editor?.dirty && editor.getActiveScopeVersionId() === summary.version.id;
  if (editor?.dirty && !editingThisVersion && !(await editor.confirmLeaveScope())) return;
  const noteLines: string[] = [];
  const affectsDialogueTotal = Boolean(dialogueTotalIds.value?.includes(summary.version.id));
  if (summary.hasUnsyncedNote || editingThisVersion) {
    noteLines.push(
      "⚠️ 警告：该版本包含尚未同步到磁盘的随记内容（或未保存草稿），删除版本会连同数据库中的版本随记永久删除且无法恢复！建议先同步或复制备份后再删除。",
    );
  } else if (summary.hasNoteContent) {
    noteLines.push(
      summary.noteRemotePath
        ? `该版本附带随记记录将被移除，已同步到磁盘的 Markdown 文件会原样保留。`
        : `该版本附带的数据库随记记录将被永久删除。`,
    );
  }
  const details = [
    `该版本下的 ${summary.totalCaptureCount} 张截图不会被删除，但会转为「未归属版本」。`,
    ...(affectsDialogueTotal ? ["该版本正在参与已选对话数合计。删除后将从组成清单中移除，合计会重新计算。"] : []),
    ...noteLines,
  ].join("\n\n");
  const confirmed = window.confirm(
    `确定删除版本「${summary.version.versionLabel}」吗？\n\n${details}`,
  );
  if (!confirmed) return;
  let confirmDiscardUnsyncedNote = false;
  if (summary.hasUnsyncedNote || editingThisVersion) {
    const secondConfirmed = window.confirm(
      `再次确认：版本「${summary.version.versionLabel}」存在未同步的版本随记，确定永久放弃这些随记并删除版本吗？`,
    );
    if (!secondConfirmed) return;
    confirmDiscardUnsyncedNote = true;
  }
  busy.value = true;
  try {
    try {
      await versionApi.deleteVersion(
        projectId.value,
        summary.version.id,
        confirmDiscardUnsyncedNote,
        affectsDialogueTotal,
      );
    } catch (firstError) {
      const msg = describeError(firstError);
      if (
        !confirmDiscardUnsyncedNote &&
        summary.hasNoteContent &&
        msg.includes("无法确认磁盘上的 Markdown 文件仍存在")
      ) {
        const confirmMissing = window.confirm(
          `${msg}\n\n确定放弃该版本的随记并永久删除版本「${summary.version.versionLabel}」吗？`,
        );
        if (!confirmMissing) return;
        await versionApi.deleteVersion(projectId.value, summary.version.id, true, affectsDialogueTotal);
      } else {
        throw firstError;
      }
    }
    toast.success(`已删除版本「${summary.version.versionLabel}」`);
    if (selectedVersionId.value === summary.version.id) {
      selectedVersionId.value = null;
    }
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function bindExistingInstallation(
  entry: ProjectVersionInstallationView,
  versionId: string | null,
) {
  if (!projectId.value) return;
  busy.value = true;
  try {
    await versionApi.bindInstallation({
      projectId: projectId.value,
      projectVersionId: versionId,
      engineIntegrationId: entry.installation.engineIntegrationId,
      installDirectory: entry.installation.engineIntegrationId
        ? null
        : entry.installation.installDirectory,
    });
    toast.success(versionId ? "已关联安装目录到当前版本" : "已解除安装目录的版本关联");
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function pickAndBindDirectory(versionId: string | null) {
  if (!projectId.value) return;
  const current = projectId.value;
  const dir = await pickDirectory();
  if (!dir) return;
  busy.value = true;
  try {
    await versionApi.bindInstallation({
      projectId: current,
      projectVersionId: versionId,
      installDirectory: dir,
      addCaptureSource: true,
    });
    const bridge = await detectAndInstallBridgeIfRenpy(current, dir);
    if (bridge.installed) {
      toast.success("已绑定本机安装目录、同步加入截图来源，并自动安装 Ren'Py 插件");
    } else if (bridge.error) {
      toast.success("已登记并绑定本机安装目录，并同步加入捕获页截图来源");
      toast.error(`检测到 Ren'Py 目录，但自动安装 Bridge 插件失败：${bridge.error}`);
    } else {
      toast.success("已登记并绑定本机安装目录，并同步加入捕获页截图来源");
    }
    if (bridge.warning) toast.info(bridge.warning);
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

function openRemovalPreflight(entry: ProjectVersionInstallationView) {
  removalTarget.value = entry;
  removalDialogOpen.value = true;
}

function onInstallationRemoved(result: RemoveInstallationResult) {
  const notes: string[] = [];
  if (result.bridgeUninstalled) notes.push("已卸载 Bridge 插件");
  if (result.removedSourceDirectories.length > 0) notes.push("已同步撤出捕获页监听目录");
  const suffix = notes.length ? `（${notes.join("、")}）` : "";
  toast.success(`已安全移除安装记录${suffix}，版本历史与归档图已完整保留`);
  void loadOverview();
}

function jumpToScreenshots(version: string) {
  if (!projectId.value) return;
  void router.push({
    path: "/history",
    query: { projectId: projectId.value, version },
  });
}

async function revealDirectory(path: string) {
  try {
    await revealPath(path);
  } catch (error) {
    toast.error(describeError(error));
  }
}

async function scanInstallationMetrics(entry: ProjectVersionInstallationView) {
  if (!projectId.value || scanningInstallationId.value) return;
  scanningInstallationId.value = entry.installation.id;
  try {
    const result = await versionApi.scanInstallationStaticMetrics({
      projectId: projectId.value,
      installationId: entry.installation.id,
    });
    if (result.message) {
      toast.info(result.message);
    } else if (result.dialogueCount !== null) {
      const sourceText = result.dialogueCountSource === "bridge" ? "Bridge 实测" : "静态估算";
      toast.success(
        `已采集指标：${result.scriptVersion ? `脚本 ${result.scriptVersion} · ` : ""}${result.dialogueCount.toLocaleString()} 句对话（${sourceText}）`,
      );
    } else if (result.scriptVersion) {
      toast.success(`已读取脚本版本：${result.scriptVersion}`);
    } else {
      toast.info("未在明文脚本中识别到版本号或对话块；如脚本已打包 .rpa，可通过 Ren'Py 插件启动一次游戏采集。");
    }
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    scanningInstallationId.value = null;
  }
}

async function assignAllUnassignedToVersion() {
  if (!projectId.value || !overview.value || !unassignedTargetVersionId.value || busy.value) {
    return;
  }
  const target = overview.value.versions.find(
    (entry) => entry.version.id === unassignedTargetVersionId.value,
  );
  if (!target) return;
  const count = overview.value.unassignedCaptureCount;
  if (count <= 0) return;
  const confirmed = window.confirm(
    `确定将当前项目全部 ${count} 张「未归属版本」截图一键归属到版本「${target.version.versionLabel}」吗？\n\n仅更新数据库版本归属，不会移动或修改磁盘上的任何图片文件。`,
  );
  if (!confirmed) return;
  busy.value = true;
  try {
    const updated = await versionApi.assignUnassignedCapturesVersion(
      projectId.value,
      target.version.id,
    );
    toast.success(`已将 ${updated} 张未归属截图归属至「${target.version.versionLabel}」`);
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function setExclusiveRepresentative(entry: ProjectVersionInstallationView) {
  if (!projectId.value || !selectedSummary.value || busy.value) return;
  busy.value = true;
  try {
    await versionApi.setInstallationMetricsInclusion({
      projectId: projectId.value,
      projectVersionId: selectedSummary.value.version.id,
      mode: "exclusive",
      installationId: entry.installation.id,
    });
    toast.success(`已将「${entry.installation.directoryName}」设为本版唯一代表（其他目录标记为未计入副本）`);
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function toggleInstallationInclusion(entry: ProjectVersionInstallationView) {
  if (!projectId.value || !selectedSummary.value || busy.value) return;
  const next = entry.installation.metricsInclusion === "included" ? "excluded" : "included";
  busy.value = true;
  try {
    await versionApi.setInstallationMetricsInclusion({
      projectId: projectId.value,
      projectVersionId: selectedSummary.value.version.id,
      mode: "set",
      installationId: entry.installation.id,
      inclusion: next,
    });
    toast.success(
      next === "included"
        ? `已将「${entry.installation.directoryName}」计入本版统计`
        : `已将「${entry.installation.directoryName}」移出本版统计（保留关联）`,
    );
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function includeAllInstallations() {
  if (!projectId.value || !selectedSummary.value || busy.value) return;
  busy.value = true;
  try {
    await versionApi.setInstallationMetricsInclusion({
      projectId: projectId.value,
      projectVersionId: selectedSummary.value.version.id,
      mode: "include_all",
    });
    toast.success("已将当前版本全部现存安装目录计入汇总求和");
    await loadOverview();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

watch(projectId, () => {
  overview.value = null;
  sourceDirs.value = [];
  selectedVersionId.value = null;
  intentionalUnassignedSelection.value = false;
  unassignedTargetVersionId.value = "";
  dialogueDialogOpen.value = false;
  dialogueExternalOverview.value = null;
  preferredConnectorProfileId.value = "";
  editDialogOpen.value = false;
  editTarget.value = null;
  editPrefill.value = null;
  splitInstallationTarget.value = null;
  removalDialogOpen.value = false;
  removalTarget.value = null;
  scanningInstallationId.value = null;
  void loadOverview();
}, { flush: "sync" });
onMounted(() => void initialize());
</script>

<template>
  <section class="versions-page">
    <PageHeader
      eyebrow="游玩档案与复盘"
      title="版本"
      description="按游戏发行版本管理截图归属、归档体积、游玩时长与挂机扣减、双层 Markdown 随记及安装目录安全移除。"
    >
      <template #actions>
        <div class="versions-project">
          <span>项目</span>
          <ProjectSelect
            :model-value="projectId"
            :projects="projects"
            :engine-versions="engineVersions"
            label="当前项目"
            @update:model-value="onSelectProject"
            @open="refreshEngineBadges"
          />
        </div>
        <button
          type="button"
          class="primary-action"
          :disabled="!projectId || busy"
          @click="openCreateDialog"
        >
          <Plus :size="16" />新建版本
        </button>
        <button
          type="button"
          class="secondary-action"
          :disabled="!projectId || loading"
          @click="loadOverview"
        >
          <RefreshCw :size="16" :class="{ 'animate-spin': loading }" />刷新
        </button>
      </template>
    </PageHeader>

    <div v-if="errorMessage" class="capture-alert" role="alert">{{ errorMessage }}</div>

    <div v-if="!projectId && !loading" class="versions-empty-card">
      <Layers :size="28" />
      <h3>尚未选择项目</h3>
      <p>请先在「项目」页创建一个游戏项目，即可按版本记录游玩历史。</p>
    </div>

    <template v-else-if="overview && overview.projectId === projectId">
      <div class="versions-summary-strip" aria-label="作品版本汇总">
        <article class="metric-tile">
          <span class="metric-label"><Layers :size="14" />已记录版本</span>
          <strong class="metric-value">{{ overview.totalVersionCount }}</strong>
          <span class="metric-sub">当前活跃：{{ activeVersion?.versionLabel ?? "未指定" }}</span>
        </article>
        <article class="metric-tile">
          <span class="metric-label"><Images :size="14" />归档截图</span>
          <strong class="metric-value">{{ overview.totalArchivedCaptureCount.toLocaleString() }} 张</strong>
          <span class="metric-sub" title="按已记录的归档文件规格统计">
            已归档体积：{{ formatArchiveBytes(overview.totalArchivedBytes) }}
          </span>
        </article>
        <article class="metric-tile" :title="dialogueTileTooltip">
          <div class="metric-tile-head">
            <span class="metric-label"><MessageSquare :size="14" />对话块</span>
            <button
              type="button"
              class="metric-inline-action"
              title="配置对话数合计"
              aria-label="配置对话数合计"
              :disabled="loading || dialogueSaving"
              @click="openDialogueConfig"
            >
              <SlidersHorizontal :size="12" aria-hidden="true" />
              {{ dialogueTotalIds !== null ? "调整合计" : "配置合计" }}
            </button>
          </div>
          <strong class="metric-value metric-value--ratio">
            <span>{{ dialogueCurrentVersion?.dialogueCount?.toLocaleString() ?? "—" }}</span>
            <template v-if="dialogueTotalIds !== null">
              <span class="metric-ratio-sep" aria-hidden="true">/</span>
              <span class="metric-ratio-total">{{ dialogueTotalCount.toLocaleString() }}</span>
            </template>
          </strong>
          <span class="metric-sub" :title="dialogueTileTooltip">
            <template v-if="dialogueTotalIds !== null">
              {{ dialogueCurrentVersion ? `${dialogueCurrentVersion.versionLabel} · ` : "" }}
              <template v-if="dialogueMissingRepresentatives.length">
                已知小计（{{ dialogueMissingRepresentatives.length }} 未测）
              </template>
              <template v-else>
                合计 {{ dialogueRepresentatives.length }} 包
              </template>
            </template>
            <template v-else>
              {{ dialogueCurrentVersion ? `当前版本 · ${dialogueCurrentVersion.versionLabel}` : "未设当前版本" }}
            </template>
          </span>
        </article>
        <article class="metric-tile">
          <span class="metric-label"><Clock :size="14" />有效游玩时长</span>
          <strong class="metric-value">{{ formatPlayDuration(overview.totalEffectivePlaySeconds) }}</strong>
          <span class="metric-sub">
            <template v-if="overview.activePlaySessionId">正在计时中 · </template>
            已扣挂机 {{ formatPlayDuration(overview.totalIdleDeductionSeconds) }}
          </span>
        </article>
        <article class="metric-tile">
          <span class="metric-label"><FolderOpen :size="14" />本机安装目录</span>
          <strong class="metric-value">{{ presentInstallations.length }}</strong>
          <span class="metric-sub">已移除历史安装：{{ removedInstallations.length }} 个</span>
        </article>
      </div>

      <div class="versions-workspace">
        <aside class="versions-rail" aria-label="版本列表">
          <button
            type="button"
            class="version-card unassigned-card"
            :class="{ selected: selectedVersionId === null }"
            @click="selectVersion(null)"
          >
            <div class="version-card-top">
              <strong>项目总览</strong>
              <span v-if="overview.unassignedCaptureCount > 0" class="version-pill muted">
                {{ overview.unassignedCaptureCount }} 张未归属
              </span>
              <span v-else class="version-pill muted">安装与绑定</span>
            </div>
            <div class="version-card-meta">
              <template v-if="overview.unassignedCaptureCount > 0 || overview.unassignedArchivedCaptureCount > 0">
                <span>未归属已归档 <strong class="version-card-value">{{ overview.unassignedArchivedCaptureCount.toLocaleString() }}</strong> 张</span>
                <strong class="version-card-value">{{ formatArchiveBytes(overview.unassignedArchivedBytes) }}</strong>
              </template>
              <template v-else>
                <span>安装目录 <strong class="version-card-value">{{ presentInstallations.length }}</strong> 个</span>
                <span>无未归属截图</span>
              </template>
            </div>
          </button>

          <div v-if="!overview.versions.length" class="rail-empty">
            <p>还没有版本记录。点右上角「新建版本」开始按发行版归档。</p>
          </div>

          <button
            v-for="entry in overview.versions"
            :key="entry.version.id"
            type="button"
            class="version-card"
            :class="{ selected: selectedVersionId === entry.version.id }"
            @click="selectVersion(entry.version.id)"
          >
            <div class="version-card-top">
              <strong class="version-name" :title="entry.version.versionLabel">{{ entry.version.versionLabel }}</strong>
              <div class="version-badges">
                <span v-if="entry.version.isActive" class="version-pill active">当前</span>
                <span v-if="entry.version.status === 'archived'" class="version-pill muted">
                  归档
                </span>
              </div>
            </div>
            <div class="version-card-meta">
              <span>
                <strong class="version-card-value">
                  {{ entry.archivedCaptureCount.toLocaleString() }} / {{ entry.totalCaptureCount.toLocaleString() }}
                </strong> 张已归档
              </span>
              <strong class="version-card-value">{{ formatArchiveBytes(entry.archivedBytes) }}</strong>
            </div>
            <div
              v-if="entry.totalEffectivePlaySeconds > 0 || entry.activePlaySessionId || entry.version.dialogueCount !== null"
              class="version-card-meta"
            >
              <span v-if="entry.totalEffectivePlaySeconds > 0 || entry.activePlaySessionId">
                {{ entry.activePlaySessionId ? "计时中 · " : "" }}游玩
                <strong class="version-card-value">{{ formatPlayDurationShort(entry.totalEffectivePlaySeconds) }}</strong>
              </span>
              <span v-if="entry.version.dialogueCount !== null">
                对话块 <strong class="version-card-value">{{ entry.version.dialogueCount.toLocaleString() }}</strong>
              </span>
            </div>
            <div v-if="entry.version.scriptVersion || entry.presentInstallationCount > 0" class="version-card-sub">
              <span v-if="entry.version.scriptVersion" class="version-card-script" :title="entry.version.scriptVersion">
                脚本 <strong>{{ entry.version.scriptVersion }}</strong>
              </span>
              <span v-if="entry.presentInstallationCount > 0">
                <strong>{{ entry.presentInstallationCount }}</strong> 份本机安装
              </span>
            </div>
          </button>
        </aside>

        <main class="version-detail-pane">
          <template v-if="selectedSummary">
            <header class="detail-header">
              <div>
                <div class="detail-title-row">
                  <h2>{{ selectedSummary.version.versionLabel }}</h2>
                  <span v-if="selectedSummary.version.isActive" class="version-pill active">
                    当前活跃
                  </span>
                  <span
                    v-if="selectedSummary.version.status === 'archived'"
                    class="version-pill muted"
                  >
                    只读归档
                  </span>
                </div>
                <p class="detail-uuid" :title="`不可变版本 UUID：${selectedSummary.version.id}`">
                  版本 ID：{{ selectedSummary.version.id.slice(0, 8) }}…
                  <template v-if="selectedSummary.version.sourceDirectoryName">
                    · 来源目录名：{{ selectedSummary.version.sourceDirectoryName }}
                  </template>
                </p>
              </div>
              <div class="version-detail-actions">
                <button
                  v-if="!selectedSummary.version.isActive"
                  type="button"
                  class="secondary-action compact-action"
                  :disabled="busy"
                  @click="setActive(selectedSummary.version.id)"
                >
                  <CheckCircle2 :size="14" />设为当前
                </button>
                <button
                  type="button"
                  class="secondary-action compact-action"
                  :disabled="busy"
                  @click="openEditDialog(selectedSummary.version)"
                >
                  <Pencil :size="14" />编辑
                </button>
                <button
                  type="button"
                  class="secondary-action compact-action"
                  :disabled="busy"
                  @click="toggleArchiveStatus(selectedSummary.version)"
                >
                  <Archive :size="14" />
                  {{ selectedSummary.version.status === "archived" ? "恢复正常" : "标为归档" }}
                </button>
                <button
                  type="button"
                  class="secondary-action compact-action danger"
                  :disabled="busy"
                  @click="deleteVersion(selectedSummary)"
                >
                  <Trash2 :size="14" />删除
                </button>
              </div>
            </header>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>关联本机安装目录</h3>
                  <p class="card-desc">
                    同一版本可关联多份安装；更换或移除旧版目录前可先做安全预检，绝不改写历史截图归属。
                  </p>
                </div>
                <button
                  type="button"
                  class="secondary-action"
                  :disabled="busy"
                  @click="pickAndBindDirectory(selectedSummary.version.id)"
                >
                  <FolderPlus :size="15" />添加并绑定目录
                </button>
              </div>

              <div
                v-if="selectedInstallationMetricsConflict"
                class="install-conflict-banner"
                role="status"
              >
                <ShieldAlert :size="16" />
                <div class="install-conflict-body">
                  <strong>
                    {{
                      selectedInstallationMetricsConflict.kind === "same_version_variants"
                        ? `疑似同版本（${selectedInstallationMetricsConflict.scripts[0]}）的多语言/多副本安装`
                        : selectedInstallationMetricsConflict.kind === "different_or_seasons"
                          ? "检测到多份安装目录的脚本版本不同（疑似分季合集或误绑不同版本）"
                          : "当前版本关联了多份安装目录，请确认对话数统计口径"
                    }}
                  </strong>
                  <p>
                    <template v-if="selectedInstallationMetricsConflict.scriptMismatch">
                      脚本版本：{{ selectedInstallationMetricsConflict.scripts.join(" / ") }}；
                    </template>
                    <template v-if="selectedInstallationMetricsConflict.dialogueMismatch">
                      对话数：{{
                        selectedInstallationMetricsConflict.dialogues
                          .map((count) => count.toLocaleString())
                          .join(" / ")
                      }}
                      句；
                    </template>
                    <template v-if="selectedInstallationMetricsConflict.kind === 'same_version_variants'">
                      推荐在主安装行点「仅以此份为代表」（避免双语重复相加）；确认后此提示将自动收起。
                    </template>
                    <template v-else>
                      若是分季合集需要累计总对话数，可点「全部计入求和」或按行多选；若误将不同发行版绑在同一版本，可点该行「拆为新版本」。
                    </template>
                  </p>
                  <div class="install-conflict-actions">
                    <button
                      type="button"
                      class="secondary-action compact-action"
                      :disabled="busy"
                      @click="includeAllInstallations"
                    >
                      <CheckCircle2 :size="13" />全部计入求和（分季/合集）
                    </button>
                  </div>
                </div>
              </div>

              <div v-if="selectedInstallations.length" class="install-list">
                <div
                  v-for="entry in selectedInstallations"
                  :key="entry.installation.id"
                  class="install-row"
                  :class="{
                    removed: entry.installation.status === 'removed',
                    'install-excluded':
                      entry.installation.status === 'present' &&
                      selectedPresentInstallations.length > 1 &&
                      entry.installation.metricsInclusion === 'excluded',
                  }"
                >
                  <div class="install-main">
                    <div class="install-title">
                      <strong>{{ entry.installation.directoryName }}</strong>
                      <span
                        class="version-pill"
                        :class="
                          entry.installation.status === 'removed'
                            ? 'muted'
                            : entry.directoryExists
                              ? 'ok'
                              : 'warn'
                        "
                      >
                        {{
                          entry.installation.status === "removed"
                            ? "已移除记录"
                            : entry.directoryExists
                              ? "目录存在"
                              : "目录已不存在"
                        }}
                      </span>
                      <span
                        v-if="
                          entry.installation.status === 'present' &&
                          selectedPresentInstallations.length > 1 &&
                          entry.installation.metricsInclusion === 'included'
                        "
                        class="version-pill active"
                      >
                        {{
                          selectedIncludedInstallations.length === 1 ? "✓ 本版代表" : "✓ 已计入求和"
                        }}
                      </span>
                      <span
                        v-else-if="
                          entry.installation.status === 'present' &&
                          selectedPresentInstallations.length > 1 &&
                          entry.installation.metricsInclusion === 'excluded'
                        "
                        class="version-pill muted"
                      >
                        未计入（副本）
                      </span>
                      <span
                        v-if="
                          entry.installation.status === 'present' &&
                          captureSourceState(entry.installation.installDirectory) === 'enabled'
                        "
                        class="version-pill ok"
                      >
                        已加入截图来源
                      </span>
                      <span
                        v-else-if="
                          entry.installation.status === 'present' &&
                          captureSourceState(entry.installation.installDirectory) === 'paused'
                        "
                        class="version-pill muted"
                      >
                        截图来源已暂停
                      </span>
                      <span
                        v-else-if="entry.installation.status === 'present'"
                        class="version-pill warn"
                      >
                        未加入截图来源
                      </span>
                      <span v-if="entry.engineVersion" class="version-pill muted">
                        SDK {{ entry.engineVersion }}
                      </span>
                      <span v-if="entry.bridgeVersion" class="version-pill muted">
                        Bridge {{ entry.bridgeVersion }}
                      </span>
                      <span v-if="entry.detectedScriptVersion" class="version-pill muted">
                        脚本 {{ entry.detectedScriptVersion }}
                      </span>
                      <span v-if="entry.detectedDialogueCount !== null" class="version-pill muted">
                        {{ entry.detectedDialogueCount.toLocaleString() }} 句（{{ dialogueSourceLabel(entry.detectedDialogueSource) }}）
                      </span>
                    </div>
                    <span class="install-path" :title="entry.installation.installDirectory">
                      {{ entry.installation.installDirectory }}
                    </span>
                  </div>
                  <div v-if="entry.installation.status === 'present'" class="install-actions">
                    <button
                      v-if="
                        selectedPresentInstallations.length > 1 &&
                        !(
                          entry.installation.metricsInclusion === 'included' &&
                          selectedIncludedInstallations.length === 1
                        )
                      "
                      type="button"
                      class="secondary-action"
                      :disabled="busy"
                      title="仅将此目录作为本版唯一统计代表，其他目录标记为未计入副本"
                      @click="setExclusiveRepresentative(entry)"
                    >
                      <CheckCircle2 :size="14" />仅以此份为代表
                    </button>
                    <button
                      v-if="selectedPresentInstallations.length > 1"
                      type="button"
                      class="secondary-action"
                      :disabled="busy"
                      :title="
                        entry.installation.metricsInclusion === 'included'
                          ? '取消将此目录计入本版统计'
                          : '一并计入本版统计（多份计入时自动累加对话数）'
                      "
                      @click="toggleInstallationInclusion(entry)"
                    >
                      {{ entry.installation.metricsInclusion === "included" ? "取消计入" : "计入求和" }}
                    </button>
                    <button
                      v-if="selectedPresentInstallations.length > 1"
                      type="button"
                      class="secondary-action"
                      :disabled="busy"
                      title="以此目录新建独立版本并自动改绑过去"
                      @click="openSplitVersionDialog(entry)"
                    >
                      <Layers :size="14" />拆为新版本
                    </button>
                    <button
                      v-if="
                        entry.directoryExists &&
                        captureSourceState(entry.installation.installDirectory) === 'none'
                      "
                      type="button"
                      class="secondary-action"
                      :disabled="busy"
                      title="将此安装目录加入捕获页的截图来源监听列表"
                      @click="addInstallationToCaptureSources(entry)"
                    >
                      <FolderPlus :size="14" />加入截图来源
                    </button>
                    <button
                      v-if="entry.directoryExists"
                      type="button"
                      class="secondary-action"
                      :disabled="busy || scanningInstallationId === entry.installation.id"
                      title="读取 Bridge 实测指标，或扫描明文 .rpy 估算对话块数"
                      @click="scanInstallationMetrics(entry)"
                    >
                      <FileSearch :size="14" />
                      {{ scanningInstallationId === entry.installation.id ? "采集中…" : "采集指标" }}
                    </button>
                    <button
                      v-if="entry.directoryExists"
                      type="button"
                      class="secondary-action"
                      @click="revealDirectory(entry.installation.installDirectory)"
                    >
                      打开目录
                    </button>
                    <button
                      type="button"
                      class="secondary-action"
                      :disabled="busy"
                      @click="bindExistingInstallation(entry, null)"
                    >
                      <Link2Off :size="14" />解绑
                    </button>
                    <button
                      type="button"
                      class="secondary-action danger"
                      :disabled="busy"
                      title="删包前安全预检并移除 SV 关联（不会删除磁盘上的游戏目录）"
                      @click="openRemovalPreflight(entry)"
                    >
                      <ShieldAlert :size="14" />移除关联
                    </button>
                  </div>
                </div>
              </div>
              <p v-else class="empty-inline">
                本版本暂未绑定本机安装目录（已移除旧包的纯历史版本可保持为空）。
              </p>

              <div v-if="unboundPresentInstallations.length" class="unbound-block">
                <h4>项目内尚未绑定版本的安装目录</h4>
                <div class="install-list">
                  <div
                    v-for="entry in unboundPresentInstallations"
                    :key="entry.installation.id"
                    class="install-row"
                  >
                    <div class="install-main">
                      <div class="install-title">
                        <strong>{{ entry.installation.directoryName }}</strong>
                        <span v-if="entry.engineVersion" class="version-pill muted">
                          SDK {{ entry.engineVersion }}
                        </span>
                      </div>
                      <span class="install-path">{{ entry.installation.installDirectory }}</span>
                    </div>
                    <div class="install-actions">
                      <button
                        type="button"
                        class="secondary-action"
                        :disabled="busy"
                        @click="bindExistingInstallation(entry, selectedSummary.version.id)"
                      >
                        <Link2 :size="14" />绑定到此版本
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </section>

            <section class="detail-card">
              <div class="detail-card-head">
                <h3>版本素材与采集指标</h3>
                <button
                  type="button"
                  class="secondary-action"
                  @click="jumpToScreenshots(selectedSummary.version.id)"
                >
                  <Images :size="15" />在「截图」页查看本版
                </button>
              </div>

              <div class="stats-grid">
                <div class="stat-box">
                  <span>已归档 / 总截图</span>
                  <strong>
                    {{ selectedSummary.archivedCaptureCount }} / {{ selectedSummary.totalCaptureCount }}
                  </strong>
                  <small v-if="selectedSummary.unarchivedCaptureCount > 0" class="warn-text">
                    尚有 {{ selectedSummary.unarchivedCaptureCount }} 张未完成归档
                  </small>
                  <small v-else>全部已安全归档</small>
                </div>
                <div class="stat-box">
                  <span>分类分布</span>
                  <strong>人物 {{ selectedSummary.personCaptureCount }}</strong>
                  <small>
                    游戏截图 {{ selectedSummary.sceneCaptureCount }} · 收藏
                    {{ selectedSummary.privateCaptureCount }} · 未分类
                    {{ selectedSummary.unclassifiedCaptureCount }}
                  </small>
                </div>
                <div class="stat-box">
                  <span>归档记录体积</span>
                  <strong>{{ formatArchiveBytes(selectedSummary.archivedBytes) }}</strong>
                  <small>已计入 {{ selectedSummary.archivedBytesKnownCount }} 张归档规格</small>
                </div>
                <div class="stat-box">
                  <span>脚本版本与对话数</span>
                  <strong>{{ selectedSummary.version.scriptVersion || "未采集" }}</strong>
                  <small>
                    对话块：{{
                      selectedSummary.version.dialogueCount !== null
                        ? `${selectedSummary.version.dialogueCount.toLocaleString()}（${dialogueSourceLabel(selectedSummary.version.dialogueCountSource)}${selectedSummary.includedMetricsInstallationCount >= 2 && selectedSummary.version.dialogueCountSource !== "manual" ? ` · ${selectedSummary.includedMetricsInstallationCount} 份合计` : ""}）`
                        : selectedSummary.includedMetricsInstallationCount >= 2 &&
                            selectedSummary.includedMetricsMeasuredCount <
                              selectedSummary.includedMetricsInstallationCount
                          ? `待采集完整（已采 ${selectedSummary.includedMetricsMeasuredCount} / ${selectedSummary.includedMetricsInstallationCount} 份纳入目录，暂不合计）`
                          : "未采集"
                    }}
                  </small>
                </div>
              </div>
            </section>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>游玩时长与挂机扣减</h3>
                  <p class="card-desc">
                    通过 Scene Vault 启动游戏时按进程树自动追踪时长（关闭本应用绝不关闭游戏）；持续 5 分钟无键鼠输入或游戏在后台时自动扣减挂机时间，后续随时可手动编辑或补录历史时长。
                  </p>
                </div>
              </div>
              <PlaySessionPanel
                :project-id="projectId"
                :project-version-id="selectedSummary.version.id"
                :versions="versionList"
                :summary-totals="{
                  count: selectedSummary.playSessionCount,
                  rawSeconds: selectedSummary.totalRawPlaySeconds,
                  idleSeconds: selectedSummary.totalIdleDeductionSeconds,
                  effectiveSeconds: selectedSummary.totalEffectivePlaySeconds,
                }"
                @changed="loadOverview"
              />
            </section>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>版本随记（Markdown）</h3>
                  <p class="card-desc">
                    支持在当前版本随记（笔记/{{ selectedSummary.version.versionLabel }}.md）与项目总览（笔记/总览.md）之间切换；外部用 Obsidian 等编辑后可无损回读。
                  </p>
                </div>
              </div>
              <NoteEditorPanel
                ref="noteEditorRef"
                :project-id="projectId"
                :project-version-id="selectedSummary.version.id"
                :versions="versionList"
                :min-height="240"
              />
            </section>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>外部连接器同步（可选）</h3>
                  <p class="card-desc">
                    仅在手动推送时发送本版本的脱敏游玩指标与纯文本随记，不上传本地图片或绝对路径。
                  </p>
                </div>
              </div>
              <ExternalSyncPanel
                v-model:preferred-profile-id="preferredConnectorProfileId"
                :project-id="projectId"
                :project-name="currentProjectName"
                :project-version-id="selectedSummary.version.id"
                :version-label="selectedSummary.version.versionLabel"
                @sync-overview="dialogueExternalOverview = $event"
                @open-project-binding="selectVersion(null)"
              />
            </section>
          </template>

          <template v-else>
            <header class="detail-header">
              <div>
                <h2>项目总览</h2>
                <p class="detail-uuid">
                  管理项目默认远端作品绑定、本机安装目录，以及尚未归属到具体版本的历史截图。
                </p>
              </div>
              <div class="version-detail-actions">
                <button
                  v-if="overview.unassignedCaptureCount > 0"
                  type="button"
                  class="secondary-action compact-action"
                  @click="jumpToScreenshots('unassigned')"
                >
                  <Images :size="14" />查看未归属截图（{{ overview.unassignedCaptureCount }}）
                </button>
              </div>
            </header>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>外部作品默认绑定（可选）</h3>
                  <p class="card-desc">
                    绑在项目上，新建版本自动沿用；遇到改名续作或独立重制条目时，可在单个版本内单独指定目标。
                  </p>
                </div>
              </div>
              <ProjectExternalBindingPanel
                v-model:preferred-profile-id="preferredConnectorProfileId"
                :project-id="projectId"
                :project-name="currentProjectName"
                @sync-overview="dialogueExternalOverview = $event"
              />
            </section>

            <section
              v-if="overview.unassignedCaptureCount > 0"
              class="detail-card unassigned-assign-card"
            >
              <div class="detail-card-head">
                <div>
                  <h3>一键归属未归属截图（{{ overview.unassignedCaptureCount }} 张）</h3>
                  <p class="card-desc">
                    仅更新数据库中的版本归属字段，不会移动或修改磁盘与 NAS 上的任何图片文件。
                  </p>
                </div>
                <div v-if="overview.versions.length" class="unassigned-assign-controls">
                  <select
                    v-model="unassignedTargetVersionId"
                    class="bind-select"
                    :disabled="busy"
                    aria-label="选择一键归属的目标版本"
                  >
                    <option
                      v-for="ver in overview.versions"
                      :key="ver.version.id"
                      :value="ver.version.id"
                    >
                      {{ ver.version.versionLabel }}{{ ver.version.isActive ? "（当前）" : "" }}
                    </option>
                  </select>
                  <button
                    type="button"
                    class="primary-action compact-action"
                    :disabled="busy || !unassignedTargetVersionId"
                    @click="assignAllUnassignedToVersion"
                  >
                    <Layers :size="14" />一键全部归属
                  </button>
                </div>
                <button
                  v-else
                  type="button"
                  class="primary-action compact-action"
                  :disabled="busy"
                  @click="openCreateDialog"
                >
                  <Plus :size="14" />先新建一个版本
                </button>
              </div>
            </section>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>全部本机安装记录（{{ overview.installations.length }}）</h3>
                  <p class="card-desc">
                    Ren'Py 插件安装会自动同步到这里；你也可以手动登记其他引擎的游戏目录。
                  </p>
                </div>
                <button
                  type="button"
                  class="secondary-action"
                  :disabled="busy"
                  @click="pickAndBindDirectory(null)"
                >
                  <FolderPlus :size="15" />登记安装目录
                </button>
              </div>

              <div v-if="overview.installations.length" class="install-list">
                <div
                  v-for="entry in overview.installations"
                  :key="entry.installation.id"
                  class="install-row"
                  :class="{ removed: entry.installation.status === 'removed' }"
                >
                  <div class="install-main">
                    <div class="install-title">
                      <strong>{{ entry.installation.directoryName }}</strong>
                      <span
                        class="version-pill"
                        :class="
                          entry.installation.status === 'removed'
                            ? 'muted'
                            : entry.directoryExists
                              ? 'ok'
                              : 'warn'
                        "
                      >
                        {{
                          entry.installation.status === "removed"
                            ? "已移除"
                            : entry.directoryExists
                              ? "目录存在"
                              : "目录已不存在"
                        }}
                      </span>
                      <span v-if="entry.versionLabel" class="version-pill active">
                        {{ entry.versionLabel }}
                      </span>
                      <span v-else class="version-pill muted">未绑版本</span>
                      <span
                        v-if="
                          entry.installation.status === 'present' &&
                          captureSourceState(entry.installation.installDirectory) === 'enabled'
                        "
                        class="version-pill ok"
                      >
                        已加入截图来源
                      </span>
                      <span
                        v-else-if="
                          entry.installation.status === 'present' &&
                          captureSourceState(entry.installation.installDirectory) === 'paused'
                        "
                        class="version-pill muted"
                      >
                        截图来源已暂停
                      </span>
                      <span
                        v-else-if="entry.installation.status === 'present'"
                        class="version-pill warn"
                      >
                        未加入截图来源
                      </span>
                      <span v-if="entry.detectedScriptVersion" class="version-pill muted">
                        脚本 {{ entry.detectedScriptVersion }}
                      </span>
                      <span v-if="entry.detectedDialogueCount !== null" class="version-pill muted">
                        {{ entry.detectedDialogueCount.toLocaleString() }} 句（{{ dialogueSourceLabel(entry.detectedDialogueSource) }}）
                      </span>
                    </div>
                    <span class="install-path">{{ entry.installation.installDirectory }}</span>
                  </div>
                  <div v-if="entry.installation.status === 'present'" class="install-actions">
                    <button
                      v-if="
                        entry.directoryExists &&
                        captureSourceState(entry.installation.installDirectory) === 'none'
                      "
                      type="button"
                      class="secondary-action"
                      :disabled="busy"
                      title="将此安装目录加入捕获页的截图来源监听列表"
                      @click="addInstallationToCaptureSources(entry)"
                    >
                      <FolderPlus :size="14" />加入截图来源
                    </button>
                    <button
                      v-if="entry.directoryExists"
                      type="button"
                      class="secondary-action"
                      :disabled="busy || scanningInstallationId === entry.installation.id"
                      title="读取 Bridge 实测指标，或扫描明文 .rpy 估算对话块数"
                      @click="scanInstallationMetrics(entry)"
                    >
                      <FileSearch :size="14" />
                      {{ scanningInstallationId === entry.installation.id ? "采集中…" : "采集指标" }}
                    </button>
                    <select
                      class="bind-select"
                      :value="entry.installation.projectVersionId ?? ''"
                      :disabled="busy"
                      aria-label="绑定安装目录到版本"
                      @change="
                        bindExistingInstallation(
                          entry,
                          ($event.target as HTMLSelectElement).value || null,
                        )
                      "
                    >
                      <option value="">未绑定版本</option>
                      <option
                        v-for="ver in overview.versions"
                        :key="ver.version.id"
                        :value="ver.version.id"
                      >
                        {{ ver.version.versionLabel }}
                      </option>
                    </select>
                    <button
                      type="button"
                      class="secondary-action danger"
                      :disabled="busy"
                      @click="openRemovalPreflight(entry)"
                    >
                      <ShieldAlert :size="14" />移除关联
                    </button>
                  </div>
                </div>
              </div>
              <p v-else class="empty-inline">
                该项目暂无已登记的安装目录。
              </p>
            </section>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>未归属版本的游玩记录（{{ overview.unassignedPlaySessionCount }}）</h3>
                  <p class="card-desc">
                    尚未绑定版本的游玩记录会汇总在此，可直接扣减挂机或一键归属到指定版本。
                  </p>
                </div>
              </div>
              <PlaySessionPanel
                :project-id="projectId"
                unassigned-only
                :versions="versionList"
                @changed="loadOverview"
              />
            </section>

            <section class="detail-card">
              <div class="detail-card-head">
                <div>
                  <h3>项目总览随记（笔记/总览.md）</h3>
                  <p class="card-desc">
                    跨版本通用的角色印象、路线提示与整体记录；也可以直接切换查看或编辑各版本随记。
                  </p>
                </div>
              </div>
              <NoteEditorPanel
                ref="noteEditorRef"
                :project-id="projectId"
                :project-version-id="null"
                :versions="versionList"
                :min-height="240"
              />
            </section>
          </template>
        </main>
      </div>
    </template>

    <VersionEditDialog
      v-model:open="editDialogOpen"
      :project-id="projectId"
      :version="editTarget"
      :prefill="editPrefill"
      :dialogue-representatives="dialogueRepresentatives"
      @saved="onVersionSaved"
    />

    <DialogueTotalDialog
      v-model:open="dialogueDialogOpen"
      :versions="versionList"
      :current-version="dialogueCurrentVersion"
      :selected-ids="dialogueTotalIds"
      :works="dialogueWorks"
      :saving="dialogueSaving"
      @save="saveDialogueTotal"
    />

    <InstallationRemovalDialog
      v-model:open="removalDialogOpen"
      :project-id="projectId"
      :target="removalTarget"
      @removed="onInstallationRemoved"
    />
  </section>
</template>

<style scoped>
.versions-page {
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
  padding: 28px;
  background: var(--bg-gradient);
  background-attachment: fixed;
  color: var(--foreground);
  overflow: hidden;
}

.versions-page :deep(.page-header-actions) {
  flex-wrap: nowrap;
}

.versions-project {
  display: flex;
  width: clamp(220px, 24vw, 320px);
  min-width: 0;
  flex: 0 1 auto;
  align-items: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12px;
}

.versions-project > span {
  flex: none;
}

.versions-project :deep(.project-select-trigger) {
  flex: 1;
}

.versions-empty-card {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 48px 24px;
  border-radius: var(--radius-panel);
  border: 1px solid var(--border);
  background: var(--card);
  color: var(--muted-foreground);
}

.versions-empty-card h3 {
  margin: 0;
  color: var(--foreground);
}

.versions-summary-strip {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 12px;
  margin-bottom: 16px;
}

.metric-tile {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 14px 16px;
  border-radius: var(--radius-panel);
  border: 1px solid var(--border);
  background: var(--card);
  box-shadow: var(--card-shadow);
}

.metric-tile-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.metric-inline-action {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: 999px;
  background: color-mix(in srgb, var(--secondary) 75%, transparent);
  color: var(--foreground);
  font-size: 11px;
  font-weight: 500;
  line-height: 1.5;
  transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease, color var(--motion-fast) ease;
}

.metric-inline-action:hover:not(:disabled) {
  border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
  background: color-mix(in srgb, var(--accent) 12%, var(--secondary));
  color: var(--accent);
}

.metric-inline-action:disabled {
  opacity: 0.5;
}

.metric-value--ratio {
  display: inline-flex;
  align-items: baseline;
  gap: 5px;
  font-variant-numeric: tabular-nums;
}

.metric-ratio-sep {
  color: var(--muted-foreground);
  font-size: 0.82em;
  font-weight: 500;
}

.metric-ratio-total {
  color: var(--accent);
}

.metric-label {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--muted-foreground);
}

.metric-value {
  font-size: 22px;
  line-height: 1.2;
  font-weight: 700;
  color: var(--foreground);
}

.metric-sub {
  font-size: 12px;
  color: var(--muted-foreground);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.versions-workspace {
  display: grid;
  grid-template-columns: 310px minmax(0, 1fr);
  gap: 16px;
  flex: 1;
  min-height: 0;
}

.versions-rail {
  display: flex;
  flex-direction: column;
  gap: 8px;
  overflow-y: auto;
  padding-right: 4px;
}

.version-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  width: 100%;
  padding: 12px 14px;
  border-radius: var(--radius-panel);
  border: 1px solid var(--border);
  background: var(--card);
  text-align: left;
  cursor: pointer;
  transition: border-color var(--motion-fast), background var(--motion-fast);
}

.version-card:hover {
  border-color: color-mix(in srgb, var(--primary) 50%, var(--border));
}

.version-card.selected {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 9%, var(--card));
}

.unassigned-card {
  border-style: dashed;
}

.version-card-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.version-name {
  font-size: 14px;
  color: var(--foreground);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.version-badges {
  display: inline-flex;
  gap: 4px;
  flex-shrink: 0;
}

.version-card-meta,
.version-card-sub {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  font-size: 12px;
  color: var(--muted-foreground);
  flex-wrap: wrap;
}

.version-card-value {
  color: var(--primary);
  font-size: 13px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
}

.version-card-sub strong {
  color: var(--foreground);
  font-weight: 600;
}

.version-card-script {
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.version-pill {
  display: inline-flex;
  align-items: center;
  padding: 2px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}

.version-pill.active {
  background: color-mix(in srgb, var(--primary) 18%, transparent);
  color: var(--primary);
}

.version-pill.ok {
  background: color-mix(in srgb, var(--ok) 16%, transparent);
  color: var(--ok);
}

.version-pill.warn {
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
}

.version-pill.muted {
  background: var(--muted);
  color: var(--muted-foreground);
}

.rail-empty {
  padding: 16px;
  border-radius: var(--radius-panel);
  border: 1px dashed var(--border);
  font-size: 13px;
  color: var(--muted-foreground);
}

.version-detail-pane {
  display: flex;
  flex-direction: column;
  gap: 14px;
  overflow-y: auto;
  padding-right: 4px;
}

.detail-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  flex-wrap: wrap;
  padding: 14px 18px;
  border-radius: var(--radius-panel);
  border: 1px solid var(--border);
  background: var(--card);
}

.detail-header > div:first-child {
  min-width: 0;
  flex: 1 1 240px;
}

.detail-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.detail-title-row h2,
.detail-header h2 {
  margin: 0;
  font-size: 19px;
  color: var(--foreground);
}

.detail-uuid {
  margin: 4px 0 0;
  font-size: 12px;
  color: var(--muted-foreground);
}

.version-detail-actions {
  display: flex;
  flex-direction: row;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  flex-shrink: 0;
}

.version-detail-actions .secondary-action {
  height: 34px;
  padding: 0 12px;
  white-space: nowrap;
}

.detail-card {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 16px 18px;
  border-radius: var(--radius-panel);
  border: 1px solid var(--border);
  background: var(--card);
}

.detail-card-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}

.detail-card-head h3 {
  margin: 0;
  font-size: 15px;
  color: var(--foreground);
}

.card-desc {
  margin: 4px 0 0;
  font-size: 12px;
  color: var(--muted-foreground);
}

.stats-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

.stat-box {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 12px 14px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
}

.stat-box span {
  font-size: 12px;
  color: var(--muted-foreground);
}

.stat-box strong {
  font-size: 17px;
  color: var(--foreground);
}

.stat-box small {
  font-size: 12px;
  color: var(--muted-foreground);
}

.warn-text {
  color: var(--warn) !important;
}

.install-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.install-row {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 10px;
  padding: 12px 14px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
}

.install-row.removed {
  opacity: 0.72;
}

.install-main {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.install-title {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  font-size: 13px;
}

.install-path {
  font-size: 12px;
  color: var(--muted-foreground);
  word-break: break-all;
}

.install-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 6px;
  padding-top: 9px;
  border-top: 1px solid color-mix(in srgb, var(--border) 65%, transparent);
}

.install-actions .secondary-action {
  min-height: 30px;
  padding: 4px 10px;
  font-size: 12px;
}

.bind-select {
  height: 32px;
  padding: 0 8px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--card);
  color: var(--foreground);
  font-size: 12px;
}

.install-conflict-banner {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 10px 12px;
  border: 1px solid color-mix(in srgb, var(--warn) 45%, var(--border));
  border-radius: 8px;
  background: color-mix(in srgb, var(--warn) 8%, var(--card));
  color: var(--foreground);
  font-size: 12px;
  line-height: 1.5;
}

.install-conflict-banner svg {
  flex: none;
  margin-top: 2px;
  color: var(--warn);
}

.install-conflict-banner strong {
  display: block;
  margin-bottom: 2px;
  font-size: 13px;
}

.install-conflict-banner p {
  margin: 0;
  color: var(--muted-foreground);
}

.install-conflict-body {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
  flex: 1;
}

.install-conflict-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.install-row.install-excluded {
  opacity: 0.78;
}

.unassigned-assign-controls {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.unbound-block {
  margin-top: 8px;
  padding-top: 12px;
  border-top: 1px dashed var(--border);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.unbound-block h4 {
  margin: 0;
  font-size: 13px;
  color: var(--muted-foreground);
}

.empty-inline {
  margin: 0;
  font-size: 13px;
  color: var(--muted-foreground);
}

.secondary-action.danger:hover:not(:disabled) {
  border-color: var(--destructive);
  color: var(--destructive);
}

@media (max-width: 1200px) {
  .versions-page {
    padding: 22px 24px;
  }

  .versions-page :deep(.page-header-actions) {
    flex-wrap: wrap;
  }
}

@media (max-width: 980px) {
  .versions-summary-strip {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .versions-workspace {
    grid-template-columns: 1fr;
  }
}
</style>
