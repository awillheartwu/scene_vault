<script setup lang="ts">
import CaptureResetActions from '@/components/capture/CaptureResetActions.vue';
import { describeError } from '@/lib/vision-errors';
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRoute } from "vue-router";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Archive, CheckSquare, ExternalLink, Eye, EyeOff, FileClock, Filter, Image, Layers, RefreshCw, RotateCcw, Sparkles, Trash2, UserRound, X } from "@lucide/vue";
import CaptureThumbnail from "@/components/capture/CaptureThumbnail.vue";
import ProjectSelect from "@/components/project/ProjectSelect.vue";
import { useProjectEngineBadges } from "@/composables/useProjectEngineBadges";
import CaptureDeleteDialog from "@/components/capture/CaptureDeleteDialog.vue";
import {
  captureFileIssues,
  captureVariantReadReason,
} from "@/components/capture/capture-file-state";
import PaginationControls from "@/components/common/PaginationControls.vue";
import DebugLogPanel from "@/components/history/DebugLogPanel.vue";
import PageHeader from "@/components/layout/PageHeader.vue";
import ResponsiveDetailPanel from "@/components/layout/ResponsiveDetailPanel.vue";
import { ContextMenu } from "@/components/ui/context-menu";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useContextMenu, type ContextMenuItem } from "@/composables/useContextMenu";
import { useAdaptiveLayout } from "@/composables/useAdaptiveLayout";
import {
  captureApi,
  captureStatusLabel,
  pathFileName,
  revealPath,
  type CaptureSession,
  type Character,
  type CaptureHistoryEntry,
  type Project,
} from "@/lib/capture-api";
import {
  describeArchiveImage,
  describeSourceImage,
  formatResolution,
} from "@/lib/image-facts";
import { versionApi, type ProjectVersion } from "@/lib/version-api";
import { toast } from "@/lib/toast";

const route = useRoute();
const { isWideLayout } = useAdaptiveLayout();
const CURRENT_PROJECT_KEY = "scene-vault.capture.project";

const projects = ref<Project[]>([]);
const { engineVersions, refreshEngineBadges } = useProjectEngineBadges();
const sessions = ref<CaptureSession[]>([]);
const characters = ref<Character[]>([]);
const versions = ref<ProjectVersion[]>([]);
const projectId = ref("");
const sessionId = ref("");
const versionFilter = ref("");
const status = ref("");
const characterId = ref("");
const assigningVersion = ref(false);
const batchAssignTargetVersion = ref("");
const entries = ref<CaptureHistoryEntry[]>([]);
const page = ref(1);
const pageSize = ref(100);
const total = ref(0);
const selectedId = ref<string | null>(null);
const detailOpen = ref(false);
const loading = ref(false);
const errorMessage = ref("");
const showPrivate = ref(false);
const activeView = ref<"captures" | "logs">("captures");
const entryMenu = useContextMenu();
const unlisteners: UnlistenFn[] = [];
let componentActive = true;
const deleteTarget = ref<CaptureHistoryEntry | null>(null);
const resetActions = ref<InstanceType<typeof CaptureResetActions> | null>(null);
const resetSelectedIds = ref<string[]>([]);
const resetSelecting = ref(false);
const versionSelecting = ref(false);
const versionSelectedIds = ref<string[]>([]);
const isAnySelecting = computed(() => resetSelecting.value || versionSelecting.value);
const resetFilter = computed(() => ({
  projectId: projectId.value,
  sessionId: sessionId.value || null,
  projectVersionId:
    versionFilter.value && versionFilter.value !== "unassigned"
      ? versionFilter.value
      : null,
  unassignedVersionOnly: versionFilter.value === "unassigned",
  characterId: characterId.value || null,
  status: status.value || null,
  includePrivate: showPrivate.value,
}));
watch([projectId, sessionId, versionFilter, characterId, status, showPrivate], () => {
  resetSelectedIds.value = [];
  resetSelecting.value = false;
  versionSelectedIds.value = [];
  versionSelecting.value = false;
});
watch(resetSelecting, (active) => {
  if (active) {
    versionSelecting.value = false;
    versionSelectedIds.value = [];
  }
});

const selected = computed(() => entries.value.find((entry) => entry.id === selectedId.value) ?? entries.value[0] ?? null);
const filtered = computed(() => entries.value);

const selectedSourceLine = computed(() =>
  describeSourceImage(selected.value?.sourceImage ?? null, selected.value?.fileSize ?? null),
);
const selectedDestinationLine = computed(() =>
  describeArchiveImage(selected.value?.destinationImage ?? null),
);

const resetSelectableIds = computed(() =>
  filtered.value.filter((entry) => entry.classification !== "unclassified").map((entry) => entry.id),
);
const pageEntryIds = computed(() => filtered.value.map((entry) => entry.id));
const allPageSelectedForVersion = computed(
  () =>
    pageEntryIds.value.length > 0 &&
    pageEntryIds.value.every((id) => versionSelectedIds.value.includes(id)),
);

function startVersionSelection() {
  resetSelecting.value = false;
  resetSelectedIds.value = [];
  versionSelectedIds.value = [];
  versionSelecting.value = true;
}

function cancelVersionSelection() {
  versionSelecting.value = false;
  versionSelectedIds.value = [];
}

function toggleSelectPageForVersion() {
  if (allPageSelectedForVersion.value) {
    const pageSet = new Set(pageEntryIds.value);
    versionSelectedIds.value = versionSelectedIds.value.filter((id) => !pageSet.has(id));
  } else {
    versionSelectedIds.value = Array.from(
      new Set([...versionSelectedIds.value, ...pageEntryIds.value]),
    );
  }
}

let pendingRouteVersion: string | null = null;

async function initialize() {
  void refreshEngineBadges();
  projects.value = await captureApi.listProjects();
  const queryProjectId =
    typeof route.query.projectId === "string" ? route.query.projectId : null;
  pendingRouteVersion =
    typeof route.query.version === "string" && route.query.version.trim()
      ? route.query.version.trim()
      : null;
  const savedProjectId = localStorage.getItem(CURRENT_PROJECT_KEY);
  if (queryProjectId && projects.value.some((project) => project.id === queryProjectId)) {
    projectId.value = queryProjectId;
  } else {
    projectId.value = projects.value.some((project) => project.id === savedProjectId)
      ? savedProjectId!
      : projects.value[0]?.id ?? "";
  }
  await loadProjectFilters();
}

async function loadProjectFilters() {
  sessionId.value = "";
  characterId.value = "";
  versionFilter.value = pendingRouteVersion ?? "";
  pendingRouteVersion = null;
  batchAssignTargetVersion.value = "";
  if (!projectId.value) {
    sessions.value = [];
    characters.value = [];
    versions.value = [];
    entries.value = [];
    total.value = 0;
    return;
  }
  localStorage.setItem(CURRENT_PROJECT_KEY, projectId.value);
  const [nextSessions, nextCharacters, versionOverview] = await Promise.all([
    captureApi.listSessions(projectId.value),
    captureApi.listCharacters(projectId.value),
    versionApi.getOverview(projectId.value).catch(() => null),
  ]);
  sessions.value = nextSessions;
  characters.value = nextCharacters;
  versions.value = versionOverview?.versions.map((item) => item.version) ?? [];
  if (
    versionFilter.value &&
    versionFilter.value !== "unassigned" &&
    !versions.value.some((version) => version.id === versionFilter.value)
  ) {
    versionFilter.value = "";
  }
  page.value = 1;
  await load();
}

async function assignVersionToItems(captureItemIds: string[], targetVersionId: string | null) {
  if (!projectId.value || !captureItemIds.length) return;
  assigningVersion.value = true;
  try {
    const updated = await versionApi.assignCapturesVersion(
      projectId.value,
      targetVersionId,
      captureItemIds,
    );
    const label = targetVersionId
      ? versions.value.find((version) => version.id === targetVersionId)?.versionLabel ?? "指定版本"
      : "未归属版本";
    toast.success(`已将 ${updated} 张截图归属至「${label}」`);
    if (versionSelecting.value) {
      cancelVersionSelection();
    }
    await load();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    assigningVersion.value = false;
  }
}

let loadRequest = 0;
async function load() {
  const request = ++loadRequest;
  if (!projectId.value) return;
  loading.value = true;
  errorMessage.value = "";
  try {
    const result = await captureApi.listHistory({
      projectId: projectId.value,
      status: status.value || null,
      sessionId: sessionId.value || null,
      characterId: characterId.value || null,
      projectVersionId:
        versionFilter.value && versionFilter.value !== "unassigned"
          ? versionFilter.value
          : null,
      unassignedVersionOnly: versionFilter.value === "unassigned",
      limit: pageSize.value,
      offset: (page.value - 1) * pageSize.value,
      includePrivate: showPrivate.value,
    });
    if (request !== loadRequest) return;
    const lastPage = Math.max(1, Math.ceil(result.total / pageSize.value));
    if (page.value > lastPage) { page.value = lastPage; await load(); return; }
    entries.value = result.entries;
    total.value = result.total;
    if (!entries.value.some(entry => entry.id === selectedId.value)) selectedId.value = entries.value[0]?.id ?? null;
  } catch (error) {
    if (request === loadRequest) errorMessage.value = describeError(error);
  } finally {
    if (request === loadRequest) loading.value = false;
  }
}

function selectEntry(entry: CaptureHistoryEntry) {
  selectedId.value = entry.id;
  detailOpen.value = true;
}

function onEntryClick(entry: CaptureHistoryEntry) {
  if (resetSelecting.value) {
    if (entry.classification === "unclassified") return;
    selectedId.value = entry.id;
    resetSelectedIds.value = resetSelectedIds.value.includes(entry.id)
      ? resetSelectedIds.value.filter((id) => id !== entry.id)
      : [...resetSelectedIds.value, entry.id];
    return;
  }
  if (versionSelecting.value) {
    selectedId.value = entry.id;
    versionSelectedIds.value = versionSelectedIds.value.includes(entry.id)
      ? versionSelectedIds.value.filter((id) => id !== entry.id)
      : [...versionSelectedIds.value, entry.id];
    return;
  }
  selectEntry(entry);
}

function buildEntryItems(entry: CaptureHistoryEntry): ContextMenuItem[] {
  const items: ContextMenuItem[] = [
    { id: 'reset-item', label: '撤销图片分类…', icon: RefreshCw, disabled: entry.classification === 'unclassified' || ['queued', 'processing', 'archive_pending'].includes(entry.status), action: () => resetActions.value?.preview([entry.id]) },
    { id: "detail", label: "查看详情", icon: Eye, action: () => selectEntry(entry) },
    {
      id: "source",
      label: "显示原图",
      icon: Image,
      disabled: captureVariantReadReason(entry, "source") !== null,
      action: () => reveal(entry.sourcePath),
    },
  ];
  if (entry.destinationPath) {
    items.push({
      id: "destination",
      label: "显示归档图",
      icon: Archive,
      disabled: captureVariantReadReason(entry, "destination") !== null,
      action: () => reveal(entry.destinationPath),
    });
  }
  if (entry.destinationAvatarPath) {
    items.push({
      id: "avatar",
      label: "显示头像",
      icon: UserRound,
      disabled: captureVariantReadReason(entry, "avatar") !== null,
      action: () => reveal(entry.destinationAvatarPath),
    });
  }
  if (canReprocess(entry)) {
    items.push({
      id: "reprocess",
      label: "重新识别",
      icon: Sparkles,
      separatorBefore: true,
      disabled: loading.value,
      action: () => reprocess(entry),
    });
  }
  if (canDeleteEntry(entry)) {
    items.push({
      id: "delete-item",
      label: "从 Scene Vault 移除…",
      icon: Trash2,
      danger: true,
      separatorBefore: true,
      disabled: loading.value,
      action: () => {
        deleteTarget.value = entry;
      },
    });
  }
  return items;
}

function canDeleteEntry(entry: CaptureHistoryEntry): boolean {
  return !["queued", "processing", "archive_pending"].includes(entry.status);
}

function onEntryContext(event: MouseEvent, entry: CaptureHistoryEntry) {
  if (!entryMenu.open(event, buildEntryItems(entry))) return;
  // Right-click selects the row without opening the detail panel.
  selectedId.value = entry.id;
}

async function togglePrivate() {
  showPrivate.value = !showPrivate.value;
  page.value = 1;
  await load();
}

function onPageChange(next: number) {
  page.value = next;
  void load();
}

function onPageSizeChange(size: number) {
  pageSize.value = size;
  page.value = 1;
  void load();
}

async function initializeSettings() {
  try {
    const settings = await captureApi.getAppSettings();
    showPrivate.value = settings.showPrivateByDefault;
  } catch {
    // Keep the default hidden state when the backend is unavailable.
  }
}

function canReprocess(entry: CaptureHistoryEntry): boolean {
  // Degraded fallback: person capture archived raw because the Python engine
  // was not configured or failed before producing any output. Missing
  // annotation is only degraded when recognition also produced no face output
  // (with annotation disabled, annotatedPath is absent by design while face
  // output still exists for recognized captures).
  return (
    entry.status === "completed" &&
    entry.classification === "person" &&
    !entry.annotatedPath &&
    !entry.faceBoxJson
  );
}

async function reprocess(entry: CaptureHistoryEntry) {
  loading.value = true;
  errorMessage.value = "";
  try {
    await captureApi.retry(entry.id);
    await load();
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    loading.value = false;
  }
}

async function reveal(path: string | null) {
  if (!path) return;
  try {
    await revealPath(path);
  } catch (error) {
    errorMessage.value = describeError(error);
  }
}

watch(projectId, loadProjectFilters);
watch([sessionId, versionFilter, characterId, status], () => {
  page.value = 1;
  void load();
});

function onEntryDeleted() {
  deleteTarget.value = null;
}

async function registerHistoryListeners() {
  const registrations = await Promise.allSettled([
    listen("capture:item-updated", () => { void load(); }),
    listen<{ projectId: string }>("capture:project-files-updated", (event) => {
      if (componentActive && event.payload.projectId === projectId.value) void load();
    }),
    listen<{ captureItemId: string }>("capture:item-purged", () => {
      void load();
    }),
  ]);
  const listeners = registrations.flatMap((result) =>
    result.status === "fulfilled" ? [result.value] : [],
  );
  if (componentActive) {
    unlisteners.push(...listeners);
  } else {
    listeners.forEach((unlisten) => unlisten());
  }
}

onMounted(async () => {
  void registerHistoryListeners();
  await initializeSettings();
  if (!componentActive) return;
  await initialize();
});

onBeforeUnmount(() => {
  componentActive = false;
  loadRequest++;
  unlisteners.forEach((unlisten) => unlisten());
});
</script>

<template>
  <section class="history-page">
    <PageHeader
      eyebrow="记录与诊断"
      title="历史记录"
      description="查看截图归档结果和应用本地运行日志。"
    >
      <template #actions>
        <button v-if="activeView === 'captures'" type="button" class="secondary-action" :disabled="loading" @click="load">
          <RefreshCw :size="17" :class="{ 'animate-spin': loading }" />刷新
        </button>
      </template>
    </PageHeader>

    <Tabs v-model="activeView" class="history-view-tabs">
      <TabsList aria-label="历史内容">
        <TabsTrigger value="captures"><Image :size="16" />截图历史</TabsTrigger>
        <TabsTrigger value="logs"><FileClock :size="16" />调试日志</TabsTrigger>
      </TabsList>
    </Tabs>

    <template v-if="activeView === 'captures'">
      <div v-if="errorMessage" class="capture-alert" role="alert">{{ errorMessage }}</div>

      <div class="history-filters" aria-label="历史筛选">
        <Filter :size="17" />
        <div class="history-project-filter"><span>项目</span><ProjectSelect v-model="projectId" :projects="projects" :engine-versions="engineVersions" label="历史项目" @open="refreshEngineBadges" /></div>
        <label>版本<select v-model="versionFilter"><option value="">全部版本</option><option value="unassigned">未归属版本</option><option v-for="version in versions" :key="version.id" :value="version.id">{{ version.versionLabel }}</option></select></label>
        <label>会话<select v-model="sessionId"><option value="">全部会话</option><option v-for="session in sessions" :key="session.id" :value="session.id">{{ new Date(session.startedAt).toLocaleString() }}</option></select></label>
        <label>状态<select v-model="status"><option value="">全部状态</option><option value="awaiting_label">等待标记</option><option value="queued">排队中</option><option value="processing">处理中</option><option value="archive_pending">等待归档</option><option value="completed">已完成</option><option value="failed">失败</option></select></label>
        <label>角色<select v-model="characterId"><option value="">全部角色</option><option v-for="character in characters" :key="character.id" :value="character.id">{{ character.name }}</option></select></label>
        <button type="button" class="private-toggle" :class="{ on: showPrivate }" @click="togglePrivate">
          <EyeOff v-if="!showPrivate" :size="15" /><Eye v-else :size="15" />
          {{ showPrivate ? "收藏图可见" : "收藏图已隐藏" }}
        </button>
        <span>{{ total }} 条记录</span>
      </div>

      <div class="history-pagination-row">
        <div class="history-batch-bar">
          <CaptureResetActions
            class="history-reset-actions"
            ref="resetActions"
            triggerless
            v-model:selecting="resetSelecting"
            select-all-label="全选筛选结果"
            :has-items="resetSelectableIds.length > 0"
            :filter="resetFilter"
            :selected-ids="resetSelectedIds"
            :selectable-ids="resetSelectableIds"
            @clear="resetSelectedIds = []"
            @select-all="resetSelectedIds = $event"
            @updated="load"
          />
          <template v-if="!isAnySelecting">
            <button
              v-if="resetSelectableIds.length > 0"
              type="button"
              class="secondary-action history-batch-btn"
              :disabled="!projectId"
              title="多选已分类截图，撤回为待标记并可选清理归档文件（保留版本印记）"
              @click="resetActions?.startSelection()"
            >
              <RotateCcw :size="14" />撤销图片
            </button>
            <button
              v-if="filtered.length > 0 && versions.length > 0"
              type="button"
              class="secondary-action history-batch-btn"
              :disabled="!projectId"
              title="多选截图（含未分类）批量修改所属游戏版本，不改动磁盘文件"
              @click="startVersionSelection"
            >
              <Layers :size="14" />迁移版本
            </button>
          </template>
          <div v-else-if="versionSelecting" class="history-batch-version">
            <span class="history-batch-count">已选 {{ versionSelectedIds.length }} 张</span>
            <button
              type="button"
              class="secondary-action history-batch-btn"
              :disabled="!pageEntryIds.length"
              @click="toggleSelectPageForVersion"
            >
              <CheckSquare :size="14" />{{ allPageSelectedForVersion ? "取消本页" : "全选本页" }}
            </button>
            <select v-model="batchAssignTargetVersion" :disabled="assigningVersion" aria-label="批量迁移目标版本">
              <option value="">设为未归属</option>
              <option v-for="version in versions" :key="version.id" :value="version.id">
                {{ version.versionLabel }}
              </option>
            </select>
            <button
              type="button"
              class="primary-action history-batch-btn"
              :disabled="assigningVersion || !versionSelectedIds.length"
              @click="assignVersionToItems(versionSelectedIds, batchAssignTargetVersion || null)"
            >
              <Layers :size="14" />迁移到该版本（{{ versionSelectedIds.length }}）
            </button>
            <button
              type="button"
              class="secondary-action history-batch-btn"
              @click="cancelVersionSelection"
            >
              <X :size="14" />退出
            </button>
          </div>
        </div>
        <PaginationControls
          v-if="total > 0"
          :page="page"
          :page-size="pageSize"
          :total="total"
          @update:page="onPageChange"
          @update:page-size="onPageSizeChange"
        />
      </div>

      <div class="history-workspace">
        <div class="history-list" role="list" aria-label="截图历史记录">
          <div
            v-for="entry in filtered"
            :key="entry.id"
            role="listitem"
            class="history-row"
            :class="{
              selected: !isAnySelecting && selected?.id === entry.id,
              'reset-selected':
                (resetSelecting && resetSelectedIds.includes(entry.id)) ||
                (versionSelecting && versionSelectedIds.includes(entry.id)),
            }"
            @click="onEntryClick(entry)"
            @contextmenu="onEntryContext($event, entry)"
          >
            <input
              v-if="resetSelecting"
              class="history-selection"
              :disabled="entry.classification === 'unclassified'"
              v-model="resetSelectedIds"
              type="checkbox"
              :value="entry.id"
              :aria-label="`勾选撤销 ${pathFileName(entry.sourcePath)}`"
              @click.stop
              @keydown.stop
            />
            <input
              v-else-if="versionSelecting"
              class="history-selection"
              v-model="versionSelectedIds"
              type="checkbox"
              :value="entry.id"
              :aria-label="`勾选迁移版本 ${pathFileName(entry.sourcePath)}`"
              @click.stop
              @keydown.stop
            />
            <button
              type="button"
              class="history-row-select"
              data-context-allow
              :aria-label="`查看 ${pathFileName(entry.sourcePath)}`"
              :aria-describedby="`history-version-${entry.id}`"
            >
            <div class="history-thumb"><CaptureThumbnail :item="entry" variant="destination" fallback-variant="source" /></div>
            <div class="history-main">
              <strong>{{ pathFileName(entry.sourcePath) }}</strong>
              <span>
                {{ new Date(entry.capturedAt).toLocaleString() }} · {{ entry.projectName }}
              </span>
            </div>
            <div class="history-character"><UserRound :size="15" /><span>{{ entry.characterName || "未标记" }}</span></div>
            <div
              :id="`history-version-${entry.id}`"
              class="history-version"
              :class="{ unassigned: !entry.versionLabel }"
              :title="entry.versionLabel ?? '未归属版本'"
            >
              <Layers :size="11" aria-hidden="true" />
              <span>{{ entry.versionLabel ?? "未归属版本" }}</span>
            </div>
            <div class="history-media">
              <span>原图 {{ formatResolution(entry.sourceImage?.width, entry.sourceImage?.height) ?? "—" }}</span>
              <span>归档 {{ formatResolution(entry.destinationImage?.width, entry.destinationImage?.height) ?? "—" }}</span>
            </div>
            <div class="history-status">
              <span class="status-pill" :data-status="entry.status">{{ captureStatusLabel(entry.status, entry.failureStage) }}</span>
              <span
                v-for="issue in captureFileIssues(entry)"
                :key="issue.kind"
                class="file-state-chip"
                :data-state="issue.state"
              >{{ issue.label }}</span>
            </div>
            </button>
          </div>
          <div v-if="!filtered.length && !loading" class="history-empty">没有符合筛选条件的截图。</div>
        </div>

        <ResponsiveDetailPanel
          v-if="selected"
          :open="detailOpen"
          :title="pathFileName(selected.sourcePath)"
          description="记录详情"
          @update:open="detailOpen = $event"
        >
          <div class="history-detail">
            <div v-if="isWideLayout" class="history-detail-heading">
              <div class="history-detail-title">
                <span class="eyebrow">记录详情</span>
                <h2>{{ pathFileName(selected.sourcePath) }}</h2>
              </div>
            </div>
            <div class="detail-preview">
              <CaptureThumbnail
                :item="selected"
                :variant="selected.destinationPath ? 'destination' : 'source'"
                :fallback-variant="selected.destinationPath ? 'source' : undefined"
                size="full"
              />
            </div>

            <dl>
              <div><dt>状态</dt><dd>{{ captureStatusLabel(selected.status, selected.failureStage) }}</dd></div>
              <div
                v-for="issue in captureFileIssues(selected)"
                :key="issue.kind"
                class="file-issue-row"
              >
                <dt>{{ issue.kind === "source" ? "原图" : "目标文件" }}</dt>
                <dd :data-state="issue.state">{{ issue.label }}</dd>
              </div>
              <div><dt>角色</dt><dd>{{ selected.characterName || "未标记" }}</dd></div>
              <div>
                <dt>版本</dt>
                <dd class="detail-version-assign">
                  <Layers :size="13" aria-hidden="true" />
                  <select
                    :value="selected.projectVersionId ?? ''"
                    :disabled="assigningVersion"
                    aria-label="修改截图归属版本"
                    @change="
                      assignVersionToItems(
                        [selected.id],
                        ($event.target as HTMLSelectElement).value || null,
                      )
                    "
                  >
                    <option value="">未归属版本</option>
                    <option v-for="version in versions" :key="version.id" :value="version.id">
                      {{ version.versionLabel }}
                    </option>
                  </select>
                </dd>
              </div>
              <div v-if="selectedSourceLine"><dt>原图</dt><dd>{{ selectedSourceLine }}</dd></div>
              <div v-if="selectedDestinationLine">
                <dt>归档图</dt>
                <dd :title="selectedDestinationLine.tooltip ?? undefined">
                  {{ selectedDestinationLine.text }}
                </dd>
              </div>
              <div><dt>会话</dt><dd>{{ selected.sessionStatus }}</dd></div>
              <div><dt>捕获时间</dt><dd>{{ new Date(selected.capturedAt).toLocaleString() }}</dd></div>
              <div v-if="selected.processingWarningsJson !== '[]'"><dt>处理提示</dt><dd>{{ selected.processingWarningsJson }}</dd></div>
              <div v-if="selected.errorMessage" class="detail-error"><dt>错误</dt><dd>{{ selected.errorMessage }}</dd></div>
            </dl>

            <div class="detail-paths">
              <button
                type="button"
                :disabled="captureVariantReadReason(selected, 'source') !== null"
                :title="captureVariantReadReason(selected, 'source') ?? '在文件管理器中定位原图'"
                @click="reveal(selected.sourcePath)"
              ><Image :size="16" />显示原图<ExternalLink :size="13" /></button>
              <button
                v-if="selected.destinationPath"
                type="button"
                :disabled="captureVariantReadReason(selected, 'destination') !== null"
                :title="captureVariantReadReason(selected, 'destination') ?? '在文件管理器中定位归档图'"
                @click="reveal(selected.destinationPath)"
              ><Archive :size="16" />显示归档图<ExternalLink :size="13" /></button>
              <button
                v-if="selected.destinationAvatarPath"
                type="button"
                :disabled="captureVariantReadReason(selected, 'avatar') !== null"
                :title="captureVariantReadReason(selected, 'avatar') ?? '在文件管理器中定位头像'"
                @click="reveal(selected.destinationAvatarPath)"
              ><UserRound :size="16" />显示头像<ExternalLink :size="13" /></button>
              <button v-if="canReprocess(selected)" type="button" :disabled="loading" @click="reprocess(selected)"><Sparkles :size="16" />重新识别<ExternalLink :size="13" /></button>
            </div>
          </div>
        </ResponsiveDetailPanel>

        <ResponsiveDetailPanel v-else :open="false" title="记录详情">
          <div class="history-detail empty">选择一条历史记录查看详情。</div>
        </ResponsiveDetailPanel>
      </div>
    </template>

    <DebugLogPanel v-else />
    <CaptureDeleteDialog
      v-if="deleteTarget"
      :capture-item="deleteTarget"
      @close="deleteTarget = null"
      @deleted="onEntryDeleted"
    />
    <ContextMenu :menu="entryMenu" />
  </section>
</template>

<style scoped>
.history-project-filter { display: flex; min-width: 0; max-width: 100%; align-items: center; gap: 6px; color: var(--muted-foreground); font-size: 12px; }
.history-project-filter > span { flex: none; }
.history-project-filter :deep(.project-select-trigger) { width: 260px; max-width: 100%; flex: 1; }
.history-batch-bar { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.history-batch-version { display: inline-flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.history-batch-count { color: var(--muted-foreground); font-size: 12px; white-space: nowrap; }
.history-batch-btn { min-height: 32px; padding: 5px 10px; font-size: 12px; }
.history-batch-version select,
.detail-version-assign select {
  height: 32px;
  padding: 0 8px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--background);
  color: var(--foreground);
  font-size: 12px;
}
.detail-version-assign { display: inline-flex; align-items: center; gap: 6px; }

.history-page > :deep(.page-header) {
  flex: none;
}

.history-view-tabs {
  flex: none;
  margin-bottom: 12px;
}

.history-view-tabs :deep([data-slot="tabs-list"]) {
  width: 100%;
  height: 42px;
  justify-content: flex-start;
  gap: 4px;
  padding: 0;
  border-bottom: 1px solid var(--border);
  border-radius: 0;
  background: transparent;
}

.history-view-tabs :deep([data-slot="tabs-trigger"]) {
  height: 42px;
  flex: none;
  gap: 7px;
  padding: 0 16px;
  border-radius: 8px 8px 0 0;
  color: var(--muted-foreground);
  font-size: 12px;
}

.history-view-tabs :deep([data-slot="tabs-trigger"][data-state="active"]) {
  border-color: var(--border);
  border-bottom-color: var(--card);
  background: var(--card);
  color: var(--foreground);
  box-shadow: inset 0 -2px var(--accent);
}

.history-list {
  border-right: 0;
  overflow-x: auto;
}

.history-detail {
  min-height: 0;
  padding: 20px;
  overflow: visible;
  background: transparent;
}

.history-detail.empty {
  display: grid;
  height: 100%;
  min-height: 220px;
  place-items: center;
  color: var(--muted-foreground);
  font-size: 12px;
}

.history-workspace :deep(.responsive-detail-panel.is-static) {
  min-width: 0;
  min-height: 0;
  overflow-y: auto;
  border-left: 1px solid var(--border);
  background: color-mix(in srgb, var(--card) 92%, transparent);
}

@media (max-width: 1439px) {
  .history-page {
    padding: 22px 24px;
  }

  .history-filters {
    flex-wrap: wrap;
    row-gap: 8px;
  }

  .history-workspace {
    grid-template-columns: minmax(0, 1fr);
  }

  .history-workspace :deep(.responsive-detail-panel.is-static) {
    border-left: 0;
  }
}

.history-row .file-state-chip,
.file-issue-row dd[data-state] {
  padding: 2px 8px;
  border: 1px solid color-mix(in srgb, var(--destructive) 35%, var(--border));
  border-radius: 99px;
  background: color-mix(in srgb, var(--destructive) 8%, transparent);
  color: var(--destructive);
  font-size: 10px;
  line-height: 1.5;
  white-space: nowrap;
}

.history-row .file-state-chip[data-state="unavailable"],
.file-issue-row dd[data-state="unavailable"] {
  border-color: color-mix(in srgb, var(--warn) 45%, var(--border));
  background: color-mix(in srgb, var(--warn) 8%, transparent);
  color: var(--warn);
}

.history-row .file-state-chip[data-state="replaced"],
.file-issue-row dd[data-state="replaced"] {
  border-color: color-mix(in srgb, var(--warn) 45%, var(--border));
  background: color-mix(in srgb, var(--warn) 8%, transparent);
  color: var(--warn);
}

.history-row .file-state-chip[data-state="archived_only"],
.file-issue-row dd[data-state="archived_only"] {
  border-color: var(--border);
  background: color-mix(in srgb, var(--muted) 70%, transparent);
  color: var(--muted-foreground);
}

.file-issue-row dd {
  display: inline-flex;
}

.history-pagination-row { display: flex; min-width: 0; align-items: center; justify-content: space-between; gap: 12px; }
.history-reset-actions { flex: 0 0 auto; margin: 0; }
.history-pagination-row :deep(.pagination) { flex: 1 1 auto; width: auto; min-width: 0; padding: 16px 0 14px 18px; }
.history-selection { position: absolute; left: 8px; top: 8px; z-index: 2; width: 16px; height: 16px; accent-color: var(--accent); flex-shrink: 0; }

.history-row {
  position: relative;
  grid-template-columns: 116px minmax(0, 1fr) minmax(60px, 90px) minmax(88px, 128px) 138px minmax(80px, 110px);
  gap: 12px;
}
.history-row.reset-selected { background: color-mix(in srgb, var(--accent) 12%, var(--card)); box-shadow: inset 3px 0 0 var(--accent); }
.history-row-select { display: contents; color: inherit; text-align: left; cursor: pointer; }
.history-row:focus-within { outline: 2px solid var(--accent); outline-offset: -2px; }

.history-version {
  display: flex;
  width: fit-content;
  min-width: 0;
  max-width: 100%;
  align-items: center;
  gap: 4px;
  padding: 2px 6px;
  border: 1px solid color-mix(in srgb, var(--accent) 30%, var(--border));
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent) 9%, var(--card));
  color: var(--accent);
  font-size: 10px;
  line-height: 1.3;
}

.history-version.unassigned {
  border-color: var(--border);
  background: var(--secondary);
  color: var(--muted-foreground);
}

.history-version > svg { flex: none; }
.history-version > span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

.history-media {
  display: flex;
  min-width: 0;
  flex-direction: column;
  gap: 3px;
  overflow: hidden;
  color: var(--muted-foreground);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.history-character {
  min-width: 0;
}

.history-character svg {
  flex-shrink: 0;
}

.history-character span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.history-status {
  display: flex;
  min-width: 0;
  flex-direction: column;
  align-items: flex-start;
  gap: 4px;
}

.history-status .file-state-chip {
  max-width: 100%;
  overflow-wrap: anywhere;
  font-size: 11px;
  white-space: normal;
}

.history-detail-heading {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-bottom: 14px;
}

.history-detail-title {
  min-width: 0;
  flex: 1;
}

.history-detail-heading h2 {
  margin-bottom: 0;
}

@media (max-width: 900px) {
  .history-row {
    min-width: 564px;
    grid-template-columns: 72px minmax(112px, 1fr) 64px 88px 98px 72px;
    gap: 8px;
    padding: 10px 8px;
  }

  .history-thumb {
    width: 72px;
    height: 42px;
  }
}
</style>
