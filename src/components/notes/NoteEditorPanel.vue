<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import {
  AlertTriangle,
  CheckCircle2,
  CloudOff,
  CloudUpload,
  ExternalLink,
  Eye,
  FileText,
  FolderOpen,
  HardDrive,
  LoaderCircle,
  PenLine,
  RefreshCw,
  Save,
  TriangleAlert,
} from "@lucide/vue";
import { useTauriEventListeners } from "@/composables/useTauriEventListeners";
import {
  captureApi,
  pathFileName,
  revealPath,
  type NoteConflictStrategy,
  type ProjectNote,
} from "@/lib/capture-api";
import { renderSafeMarkdown } from "@/lib/markdown";
import { toast } from "@/lib/toast";
import { versionApi, type ProjectVersion } from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";

const props = withDefaults(
  defineProps<{
    projectId: string;
    projectVersionId?: string | null;
    versions?: ProjectVersion[];
    allowScopeSwitch?: boolean;
    compact?: boolean;
    fillHeight?: boolean;
    showFileMeta?: boolean;
    minHeight?: number;
  }>(),
  {
    projectVersionId: null,
    versions: undefined,
    allowScopeSwitch: true,
    compact: false,
    fillHeight: false,
    showFileMeta: true,
    minHeight: 220,
  },
);

const emit = defineEmits<{
  (event: "update:projectVersionId", versionId: string | null): void;
  (event: "note-changed", note: ProjectNote | null): void;
}>();

const { listen, isActive } = useTauriEventListeners();

const internalVersions = ref<ProjectVersion[]>([]);
const activeVersionId = ref<string | null>(props.projectVersionId ?? null);
const note = ref<ProjectNote | null>(null);
const draft = ref("");
const autoSaveNotes = ref(true);
const previewMode = ref(false);
const loading = ref(false);
const refreshing = ref(false);
const saving = ref(false);
const resolving = ref(false);
const errorMessage = ref("");
const incomingNote = ref<ProjectNote | null>(null);
const editable = computed(() => !loading.value && !resolving.value && note.value && noteMatchesScope(note.value));
let editSeq = 0;
let submittedEditSeq = 0;
let submittedContent = "";
let pendingSave: Promise<boolean> | null = null;

let loadSeq = 0;
let versionSeq = 0;
let lastFocusRefreshAt = 0;

const availableVersions = computed<ProjectVersion[]>(() =>
  props.versions !== undefined ? props.versions : internalVersions.value,
);

const dirty = computed(() => note.value !== null && draft.value !== note.value.content);
const renderedMarkdown = computed(() => renderSafeMarkdown(draft.value));

const activeVersionLabel = computed(() => {
  if (!activeVersionId.value) return null;
  return (
    availableVersions.value.find((version) => version.id === activeVersionId.value)
      ?.versionLabel ?? null
  );
});

const fileDisplayName = computed(() => {
  if (note.value?.remotePath) {
    return `笔记/${pathFileName(note.value.remotePath)}`;
  }
  return activeVersionId.value
    ? `笔记/${activeVersionLabel.value ?? "版本随记"}.md（未配置归档目录）`
    : "笔记/总览.md（未配置归档目录）";
});

const statusMeta = computed<{
  kind: ProjectNote["status"] | "idle";
  label: string;
  hint: string;
}>(() => {
  const current = note.value;
  if (!current) {
    return { kind: "idle", label: "", hint: "" };
  }
  switch (current.status) {
    case "local_only":
      return {
        kind: "local_only",
        label: "仅本地",
        hint: "尚未配置项目归档目录，内容已保存在本地数据库；配置归档目录后自动同步为 .md 文件",
      };
    case "synced":
      return {
        kind: "synced",
        label: "已同步",
        hint: current.remotePath
          ? `已同步到 ${current.remotePath}`
          : "已同步到归档目录",
      };
    case "pending":
      return {
        kind: "pending",
        label: "待同步",
        hint: current.errorMessage || "正在等待写入归档目录",
      };
    case "failed":
      return {
        kind: "failed",
        label: "同步失败",
        hint: current.errorMessage || "写入归档目录失败，后台将继续重试",
      };
    case "conflict":
      return {
        kind: "conflict",
        label: "外部冲突",
        hint:
          current.errorMessage ||
          "检测到外部编辑器同时修改，已保留备份文件，请选择保留本地或采用外部内容",
      };
    default:
      return { kind: "pending", label: "待同步", hint: "" };
  }
});

const hasRemoteFile = computed(() => Boolean(note.value?.remotePath));
const conflictBackupName = computed(() =>
  note.value?.conflictBackupPath ? pathFileName(note.value.conflictBackupPath) : null,
);

function noteMatchesScope(candidate: ProjectNote): boolean {
  return (
    candidate.projectId === props.projectId &&
    (candidate.projectVersionId ?? null) === (activeVersionId.value ?? null)
  );
}

function setNote(next: ProjectNote | null, syncDraft = true) {
  note.value = next;
  if (syncDraft) {
    draft.value = next?.content ?? "";
    incomingNote.value = null;
  }
  emit("note-changed", next);
}

function receiveUpdate(next: ProjectNote) {
  if (!noteMatchesScope(next)) return;
  const latest = incomingNote.value ?? note.value;
  if (latest && next.contentRevision < latest.contentRevision) return;
  // An undo can match the old baseline while the submitted text is still in flight.
  const editedDuringSave = saving.value && editSeq !== submittedEditSeq;
  if (editedDuringSave && next.content === submittedContent) {
    incomingNote.value = null;
    setNote(next, false);
    return;
  }
  // Keep the draft's original revision until the user explicitly accepts the update.
  if ((dirty.value || editedDuringSave) && next.content !== draft.value && (
    next.contentRevision !== note.value?.contentRevision || next.content !== note.value?.content
  )) {
    incomingNote.value = next;
    return;
  }
  incomingNote.value = null;
  setNote(next, !editedDuringSave && (!dirty.value || next.content === draft.value));
}

async function loadVersionsIfNeeded() {
  if (props.versions !== undefined || !props.allowScopeSwitch || !props.projectId) {
    internalVersions.value = [];
    return;
  }
  const seq = ++versionSeq;
  try {
    const overview = await versionApi.getOverview(props.projectId);
    if (seq !== versionSeq || !isActive()) return;
    internalVersions.value = overview.versions.map((entry) => entry.version);
  } catch {
    if (seq === versionSeq && isActive()) {
      internalVersions.value = [];
    }
  }
}

async function loadNote() {
  const seq = ++loadSeq;
  if (!props.projectId) {
    loading.value = false;
    setNote(null, true);
    errorMessage.value = "";
    return;
  }
  if (note.value && !noteMatchesScope(note.value)) setNote(null);
  loading.value = true;
  errorMessage.value = "";
  try {
    const [loaded, settings] = await Promise.all([
      captureApi.getProjectNote(props.projectId, activeVersionId.value),
      captureApi.getAppSettings().catch(() => null),
    ]);
    if (seq !== loadSeq || !isActive()) return;
    if (settings) autoSaveNotes.value = settings.autoSaveNotes;
    receiveUpdate(loaded);
  } catch (error) {
    if (seq === loadSeq && isActive()) {
      errorMessage.value = describeError(error);
      if (!dirty.value) setNote(null);
    }
  } finally {
    if (seq === loadSeq && isActive()) {
      loading.value = false;
    }
  }
}

function save(overwriteRevision?: number): Promise<boolean> {
  if (pendingSave) return pendingSave;
  if (!editable.value || !note.value) return Promise.resolve(false);
  if (!dirty.value && overwriteRevision === undefined) return Promise.resolve(true);
  pendingSave = persist(note.value, overwriteRevision ?? note.value.contentRevision).finally(() => {
    pendingSave = null;
    submittedContent = "";
    saving.value = false;
  });
  return pendingSave;
}

async function persist(base: ProjectNote, expectedRevision: number): Promise<boolean> {
  saving.value = true;
  errorMessage.value = "";
  const targetProjectId = base.projectId;
  const targetVersionId = base.projectVersionId;
  submittedContent = draft.value;
  submittedEditSeq = editSeq;

  try {
    const updated = await captureApi.updateProjectNote(targetProjectId, submittedContent, {
      projectVersionId: targetVersionId,
      expectedRevision,
    });
    if (!isActive()) return true;
    const stillMatches = editSeq === submittedEditSeq && draft.value === submittedContent;
    if (note.value?.projectId === updated.projectId && note.value?.projectVersionId === updated.projectVersionId) {
      const newer = incomingNote.value ?? note.value;
      if (newer.contentRevision <= updated.contentRevision) {
        incomingNote.value = null;
        setNote(updated, stillMatches);
      }
    }
    if (updated.status === "conflict") {
      toast.error("检测到外部编辑器同时修改，已备份外部版本，请在提示条中处理冲突");
    }
    if (stillMatches && props.projectId && updated.projectId !== props.projectId) {
      activeVersionId.value = props.projectVersionId ?? null;
      void loadVersionsIfNeeded();
      void loadNote();
    }
    return true;
  } catch (error) {
    const message = describeError(error);
    errorMessage.value = message;
    if (message.includes("外部更新") || message.includes("冲突")) {
      // Pull latest metadata without overwriting the user's unsaved draft.
      try {
        const latest = await captureApi.refreshProjectNote(targetProjectId, targetVersionId);
        if (
          isActive() &&
          note.value?.projectId === latest.projectId &&
          note.value?.projectVersionId === latest.projectVersionId
        ) {
          receiveUpdate(latest);
        }
      } catch {
        // Keep the original revision conflict message visible.
      }
    }
    return false;
  }
}

async function refreshFromDisk(silent = false) {
  if (!props.projectId || refreshing.value || saving.value || resolving.value) return;
  if (silent && !hasRemoteFile.value) return;
  const targetProjectId = props.projectId;
  const targetVersionId = activeVersionId.value;
  const previousContent = note.value?.content ?? "";
  const previousRevision = note.value?.contentRevision ?? -1;
  const seq = loadSeq;

  refreshing.value = true;
  if (!silent) errorMessage.value = "";
  try {
    const refreshed = await captureApi.refreshProjectNote(targetProjectId, targetVersionId);
    if (!isActive() || seq !== loadSeq || !noteMatchesScope(refreshed)) return;
    receiveUpdate(refreshed);
    if (!incomingNote.value && !silent) {
      if (refreshed.status === "conflict") {
        toast.error("检测到外部冲突，请选择保留本地或采用外部内容");
      } else if (
        refreshed.content !== previousContent ||
        refreshed.contentRevision !== previousRevision
      ) {
        toast.success("已从磁盘回读最新随记");
      } else {
        toast.success("已是最新内容");
      }
    }
  } catch (error) {
    if (!silent) {
      errorMessage.value = describeError(error);
    }
  } finally {
    refreshing.value = false;
  }
}

function applyLatestExternalContent() {
  if (!incomingNote.value || saving.value) return;
  setNote(incomingNote.value);
  errorMessage.value = "";
}

function overwriteWithDraft() {
  const latest = incomingNote.value;
  if (latest && window.confirm("确定用当前草稿覆盖已收到的最新内容吗？")) {
    void save(latest.contentRevision);
  }
}

let resolutionUpdate: ProjectNote | null = null;

async function resolveConflict(strategy: NoteConflictStrategy) {
  if (!props.projectId || !note.value || resolving.value || saving.value) return;
  if (strategy === "use_external" && dirty.value) {
    const confirmed = window.confirm(
      "当前编辑区还有未保存改动，采用外部内容将替换为磁盘上的外部版本。是否继续？",
    );
    if (!confirmed) return;
  }

  resolving.value = true;
  errorMessage.value = "";
  const targetProjectId = props.projectId;
  const targetVersionId = activeVersionId.value;
  try {
    if (strategy === "keep_local" && dirty.value) {
      // Persist the user's latest edits to SQLite before forcing keep_local to disk.
      const saved = await captureApi.updateProjectNote(targetProjectId, draft.value, {
        projectVersionId: targetVersionId,
        expectedRevision: note.value.contentRevision,
      });
      if (!isActive() || !noteMatchesScope(saved)) return;
      setNote(saved);
    }
    const resolved = await captureApi.resolveProjectNoteConflict(
      targetProjectId,
      strategy,
      targetVersionId,
    );
    if (!isActive() || !noteMatchesScope(resolved)) return;
    setNote(resolved, true);
    if (resolved.status !== "synced") {
      errorMessage.value = resolved.errorMessage || "随记未能同步到归档文件，请重试";
      return;
    }
    toast.success(
      strategy === "keep_local"
        ? "已保留本地内容并同步到归档文件"
        : "已采用外部文件内容",
    );
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    resolving.value = false;
    if (resolutionUpdate && resolutionUpdate.contentRevision > (note.value?.contentRevision ?? -1)) {
      receiveUpdate(resolutionUpdate);
    }
    resolutionUpdate = null;
  }
}

async function confirmLeaveScope(): Promise<boolean> {
  if (resolving.value) return false;
  if (pendingSave && !(await pendingSave)) return false;
  if (!dirty.value) return true;
  if (autoSaveNotes.value) {
    if (incomingNote.value || !(await save()) || dirty.value) {
      toast.error("当前随记尚未保存成功，请先处理冲突或保存后再切换");
      return false;
    }
    return true;
  }
  const confirmed = window.confirm(
    "当前随记有未保存改动，切换后会丢失未保存草稿。确定切换吗？",
  );
  if (confirmed) {
    setNote(incomingNote.value ?? note.value);
  }
  return confirmed;
}

async function switchScope(nextVersionId: string | null) {
  if (nextVersionId === activeVersionId.value) return;
  const canLeave = await confirmLeaveScope();
  if (!canLeave) return;
  activeVersionId.value = nextVersionId;
  emit("update:projectVersionId", nextVersionId);
  await loadNote();
}

function onScopeSelectChange(event: Event) {
  const select = event.target as HTMLSelectElement;
  const next = select.value || null;
  // Reset visual value immediately if switchScope aborts (e.g. unsaved guard).
  const previous = activeVersionId.value ?? "";
  void switchScope(next).then(() => {
    if ((activeVersionId.value ?? "") !== (next ?? "")) {
      select.value = previous;
    }
  });
}

async function openExternal() {
  if (!props.projectId || !hasRemoteFile.value) return;
  if (dirty.value && autoSaveNotes.value) {
    await save();
  }
  try {
    const result = await captureApi.openProjectNote(props.projectId, activeVersionId.value);
    if (!result.opened) {
      toast.info("笔记文件尚未同步到磁盘，请先保存一次");
    }
  } catch (error) {
    toast.error(describeError(error));
  }
}

async function revealExternal() {
  if (!props.projectId || !hasRemoteFile.value) return;
  try {
    const result = await captureApi.revealProjectNote(props.projectId, activeVersionId.value);
    if (!result.opened) {
      toast.info("笔记文件尚未同步到磁盘，请先保存一次");
    }
  } catch (error) {
    toast.error(describeError(error));
  }
}

async function revealConflictBackup() {
  if (!note.value?.conflictBackupPath) return;
  try {
    await revealPath(note.value.conflictBackupPath);
  } catch (error) {
    toast.error(describeError(error));
  }
}

function onEditorInput() {
  editSeq++;
}

function onEditorBlur() {
  if (autoSaveNotes.value && dirty.value && note.value && !saving.value && !incomingNote.value) {
    void save();
  }
}

function onEditorKeydown(event: KeyboardEvent) {
  if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
    event.preventDefault();
    void save();
  } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
    event.preventDefault();
    void save();
  }
}

function onWindowFocus() {
  const now = Date.now();
  if (now - lastFocusRefreshAt < 3000) return;
  if (dirty.value || loading.value || saving.value || refreshing.value || !hasRemoteFile.value) {
    return;
  }
  lastFocusRefreshAt = now;
  void refreshFromDisk(true);
}

watch(
  () => props.projectId,
  async (nextProjectId, previousProjectId) => {
    if (pendingSave && !(await pendingSave)) return;
    if (nextProjectId !== props.projectId) return;
    if (previousProjectId && nextProjectId !== previousProjectId && dirty.value && note.value) {
      if (autoSaveNotes.value) {
        try {
          await captureApi.updateProjectNote(previousProjectId, draft.value, {
            projectVersionId: activeVersionId.value,
            expectedRevision: note.value.contentRevision,
          });
        } catch (error) {
          errorMessage.value = `切换项目前自动保存原随记失败：${describeError(error)}；已保留原草稿内容`;
          toast.error("切换项目前自动保存原随记失败，已保留原草稿以避免丢失");
          return;
        }
      } else {
        const confirmed = window.confirm(
          "当前随记有未保存改动，切换项目后会丢失未保存草稿。确定切换吗？",
        );
        if (!confirmed) return;
      }
    }
    // When switching to a different project, clear any version ID that may still
    // belong to the previous project until the parent emits the new project's version.
    activeVersionId.value =
      previousProjectId && nextProjectId !== previousProjectId
        ? null
        : (props.projectVersionId ?? null);
    void loadVersionsIfNeeded();
    await loadNote();
  },
  { immediate: true },
);

watch(
  () => props.projectVersionId,
  async (next) => {
    const normalized = next ?? null;
    if (normalized === activeVersionId.value) return;
    // External prop change (e.g. clicking another version on Versions.vue).
    // Route through the same dirty-draft guard so unsaved edits or save errors are never lost.
    const canLeave = await confirmLeaveScope();
    if (!canLeave) {
      emit("update:projectVersionId", activeVersionId.value);
      return;
    }
    // Re-check latest prop value after async save/confirm.
    const latest = props.projectVersionId ?? null;
    if (latest === activeVersionId.value) return;
    activeVersionId.value = latest;
    if (
      latest &&
      props.versions === undefined &&
      !internalVersions.value.some((v) => v.id === latest)
    ) {
      void loadVersionsIfNeeded();
    }
    await loadNote();
  },
);

onMounted(async () => {
  window.addEventListener("focus", onWindowFocus);
  try {
    await listen<ProjectNote>("notes:updated", (event) => {
      const incoming = event.payload;
      if (!incoming) return;
      // Conflict resolution returns both intermediate and final documents itself.
      if (resolving.value && noteMatchesScope(incoming)) {
        if (!resolutionUpdate || incoming.contentRevision >= resolutionUpdate.contentRevision) {
          resolutionUpdate = incoming;
        }
        return;
      }
      receiveUpdate(incoming);
    });
  } catch {
    // Browser preview without Tauri event bridge.
  }
});

onBeforeUnmount(() => {
  window.removeEventListener("focus", onWindowFocus);
});

defineExpose({
  confirmLeaveScope,
  getActiveScopeVersionId: () => activeVersionId.value,
  saveIfDirty: async () => {
    if (dirty.value && note.value) {
      await save();
    }
  },
  refreshFromDisk: () => refreshFromDisk(false),
  reload: () => loadNote(),
  note,
  dirty,
});
</script>

<template>
  <div class="sv-note-panel" :class="{ compact, 'fill-height': fillHeight }">
    <div class="sv-note-toolbar">
      <div v-if="allowScopeSwitch" class="sv-note-scope">
        <select
          class="sv-note-scope-select"
          :value="activeVersionId ?? ''"
          :disabled="!projectId || loading || saving || resolving"
          aria-label="选择随记作用域"
          @change="onScopeSelectChange"
        >
          <option value="">项目总览（笔记/总览.md）</option>
          <option
            v-for="ver in availableVersions"
            :key="ver.id"
            :value="ver.id"
          >
            版本随记：{{ ver.versionLabel }}
          </option>
        </select>
      </div>

      <span
        v-if="note"
        class="sv-note-badge"
        :data-status="statusMeta.kind"
        :title="statusMeta.hint"
      >
        <HardDrive v-if="statusMeta.kind === 'local_only'" :size="12" />
        <CheckCircle2 v-else-if="statusMeta.kind === 'synced'" :size="12" />
        <AlertTriangle v-else-if="statusMeta.kind === 'conflict'" :size="12" />
        <CloudOff v-else-if="statusMeta.kind === 'failed'" :size="12" />
        <CloudUpload v-else :size="12" />
        {{ statusMeta.label }}
      </span>

      <div class="sv-note-actions">
        <button
          type="button"
          class="sv-note-icon"
          :class="{ active: previewMode }"
          :disabled="!note"
          :title="previewMode ? '切回编辑' : '预览 Markdown'"
          aria-label="切换编辑与预览"
          @click="previewMode = !previewMode"
        >
          <PenLine v-if="previewMode" :size="15" />
          <Eye v-else :size="15" />
        </button>
        <button
          type="button"
          class="sv-note-icon"
          :disabled="!note || !hasRemoteFile || refreshing || saving"
          :title="hasRemoteFile ? '从磁盘刷新（回读 Obsidian 等外部编辑）' : '尚未配置归档目录'"
          aria-label="从磁盘刷新"
          @click="refreshFromDisk(false)"
        >
          <RefreshCw :size="15" :class="{ 'animate-spin': refreshing }" />
        </button>
        <button
          type="button"
          class="sv-note-icon"
          :disabled="!note || !hasRemoteFile"
          :title="hasRemoteFile ? '在文件夹中显示' : '配置归档目录后可查看磁盘文件'"
          aria-label="在文件夹中显示"
          @click="revealExternal"
        >
          <FolderOpen :size="15" />
        </button>
        <button
          type="button"
          class="sv-note-icon"
          :disabled="!note || !hasRemoteFile"
          :title="hasRemoteFile ? '用外部编辑器（如 Obsidian）打开' : '配置归档目录后可外部打开'"
          aria-label="用外部编辑器打开"
          @click="openExternal"
        >
          <ExternalLink :size="15" />
        </button>
      </div>
    </div>

    <div v-if="note?.status === 'conflict' && !incomingNote" class="sv-note-conflict" role="alert">
      <div class="sv-note-conflict-head">
        <AlertTriangle :size="16" />
        <div class="sv-note-conflict-copy">
          <strong>检测到外部编辑器同时修改</strong>
          <p>
            {{
              note.errorMessage ||
              "已保留外部原文件并创建冲突备份，未发生覆盖。请选择保留本地编辑或采用外部版本："
            }}
          </p>
          <small v-if="conflictBackupName">备份文件：{{ conflictBackupName }}</small>
        </div>
      </div>
      <div class="sv-note-conflict-actions">
        <button
          type="button"
          class="sv-note-conflict-btn primary"
          :disabled="resolving || saving"
          @mousedown.prevent
          @click="resolveConflict('keep_local')"
        >
          <LoaderCircle v-if="resolving" :size="14" class="animate-spin" />
          保留本地
        </button>
        <button
          type="button"
          class="sv-note-conflict-btn"
          :disabled="resolving || saving"
          @click="resolveConflict('use_external')"
        >
          采用外部
        </button>
        <button
          v-if="note.conflictBackupPath"
          type="button"
          class="sv-note-conflict-btn ghost"
          @click="revealConflictBackup"
        >
          查看备份
        </button>
      </div>
    </div>

    <div v-else-if="incomingNote" class="sv-note-notice" role="status">
      <span>磁盘或另一窗口已更新该随记，当前保留了你的未保存草稿。</span>
      <button type="button" class="sv-note-inline-btn" :disabled="saving" @click="applyLatestExternalContent">
        加载最新内容（放弃草稿）
      </button>
      <button type="button" class="sv-note-inline-btn" :disabled="saving" @click="overwriteWithDraft">
        用我的草稿覆盖
      </button>
    </div>

    <div v-if="errorMessage" class="sv-note-error" role="alert">
      <TriangleAlert :size="15" />
      <span>{{ errorMessage }}</span>
    </div>

    <div v-if="loading && !note" class="sv-note-loading">
      <LoaderCircle class="animate-spin" :size="18" />正在加载随记…
    </div>

    <div v-else-if="!projectId" class="sv-note-loading">
      请先选择一个项目
    </div>

    <template v-else>
      <textarea
        v-if="!previewMode"
        v-model="draft"
        @input="onEditorInput"
        class="sv-note-editor"
        :style="fillHeight ? undefined : { minHeight: `${minHeight}px` }"
        :disabled="!editable"
        spellcheck="false"
        placeholder="记录游玩线索、路线要点或版本改动… 支持 Markdown（Ctrl+S / Ctrl+Enter 保存），外部用 Obsidian 编辑后可点刷新无损回读。"
        @blur="onEditorBlur"
        @keydown="onEditorKeydown"
      />
      <div
        v-else
        class="sv-note-preview markdown-body"
        :style="fillHeight ? undefined : { minHeight: `${minHeight}px` }"
        v-html="renderedMarkdown"
      />

      <footer class="sv-note-footer">
        <span v-if="showFileMeta" class="sv-note-file" :title="note?.remotePath || fileDisplayName">
          <FileText :size="12" />
          <span>{{ fileDisplayName }}</span>
        </span>
        <span v-if="note?.status === 'failed' && note.errorMessage" class="sv-note-fail-hint" :title="note.errorMessage">
          {{ note.errorMessage }}
        </span>
        <button
          type="button"
          class="sv-note-save"
          :disabled="!editable || !dirty || saving"
          @click="save()"
        >
          <LoaderCircle v-if="saving" class="animate-spin" :size="14" />
          <Save v-else :size="14" />
          {{ dirty ? "保存" : "已保存" }}
        </button>
      </footer>
    </template>
  </div>
</template>

<style scoped>
.sv-note-panel {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 0;
}

.sv-note-panel.fill-height {
  flex: 1;
  height: 100%;
}

.sv-note-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.sv-note-scope {
  min-width: 0;
  flex: 1 1 160px;
}

.sv-note-scope-select {
  width: 100%;
  height: 32px;
  padding: 0 8px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--background);
  color: var(--foreground);
  font-size: 12.5px;
}

.sv-note-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
  background: var(--muted);
  color: var(--muted-foreground);
}

.sv-note-badge[data-status="synced"] {
  background: color-mix(in srgb, var(--ok) 16%, transparent);
  color: var(--ok);
}

.sv-note-badge[data-status="pending"] {
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
}

.sv-note-badge[data-status="failed"],
.sv-note-badge[data-status="conflict"] {
  background: color-mix(in srgb, var(--destructive) 16%, transparent);
  color: var(--destructive);
}

.sv-note-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  margin-left: auto;
}

.sv-note-icon {
  display: grid;
  width: 30px;
  height: 30px;
  place-items: center;
  border: 1px solid transparent;
  border-radius: 8px;
  background: transparent;
  color: var(--muted-foreground);
  cursor: pointer;
  transition: background-color var(--motion-fast), color var(--motion-fast);
}

.sv-note-icon:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--foreground);
}

.sv-note-icon.active {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}

.sv-note-icon:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.sv-note-conflict {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 11px 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--destructive) 48%, var(--border));
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
}

.sv-note-conflict-head {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  color: var(--destructive);
}

.sv-note-conflict-copy {
  display: flex;
  flex-direction: column;
  gap: 3px;
  font-size: 12px;
  line-height: 1.5;
}

.sv-note-conflict-copy strong {
  font-size: 12.5px;
}

.sv-note-conflict-copy p,
.sv-note-conflict-copy small {
  margin: 0;
  color: var(--foreground);
}

.sv-note-conflict-copy small {
  color: var(--muted-foreground);
}

.sv-note-conflict-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.sv-note-conflict-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 30px;
  padding: 0 11px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--card);
  color: var(--foreground);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}

.sv-note-conflict-btn.primary {
  border-color: transparent;
  background: var(--primary);
  color: var(--primary-foreground);
}

.sv-note-conflict-btn.ghost {
  background: transparent;
  color: var(--muted-foreground);
}

.sv-note-conflict-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.sv-note-notice {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 11px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--warn) 45%, var(--border));
  background: color-mix(in srgb, var(--warn) 10%, var(--card));
  color: var(--foreground);
  font-size: 12px;
}

.sv-note-inline-btn {
  flex: none;
  padding: 4px 9px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--card);
  color: var(--foreground);
  font-size: 11.5px;
  font-weight: 600;
  cursor: pointer;
}

.sv-note-error {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 8px 10px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 12px;
  line-height: 1.45;
}

.sv-note-loading {
  display: flex;
  flex: 1;
  min-height: 120px;
  align-items: center;
  justify-content: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12.5px;
}

.sv-note-editor,
.sv-note-preview {
  width: 100%;
  min-height: 0;
  padding: 11px 13px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
  color: var(--foreground);
  user-select: text;
}

.sv-note-panel.fill-height .sv-note-editor,
.sv-note-panel.fill-height .sv-note-preview {
  flex: 1;
}

.sv-note-editor {
  resize: vertical;
  outline: none;
  font-family: "Cascadia Code", "JetBrains Mono", "Consolas", monospace;
  font-size: 13px;
  line-height: 1.65;
}

.sv-note-panel.fill-height .sv-note-editor {
  resize: none;
}

.sv-note-editor:focus {
  border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--ring) 20%, transparent);
}

.sv-note-preview {
  overflow-y: auto;
}

.sv-note-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.sv-note-file {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  flex: 1;
  color: var(--muted-foreground);
  font-size: 11.5px;
  overflow: hidden;
}

.sv-note-file span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sv-note-fail-hint {
  max-width: 220px;
  overflow: hidden;
  color: var(--destructive);
  font-size: 11px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sv-note-save {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 32px;
  flex: none;
  margin-left: auto;
  padding: 0 13px;
  border: 1px solid transparent;
  border-radius: var(--radius-control);
  background: var(--accent-gradient);
  color: var(--accent-foreground);
  font-size: 12px;
  font-weight: 700;
  cursor: pointer;
}

.sv-note-save:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.sv-note-panel.compact {
  gap: 8px;
}

.sv-note-panel.compact .sv-note-editor,
.sv-note-panel.compact .sv-note-preview {
  padding: 10px 11px;
  font-size: 12.5px;
}
</style>

<style>
/* Non-scoped styles for v-html sanitized Markdown preview across all pages. */
.markdown-body {
  font-size: 13px;
  line-height: 1.7;
}

.markdown-body .md-empty {
  color: var(--muted-foreground);
  font-style: italic;
}

.markdown-body h1,
.markdown-body h2,
.markdown-body h3,
.markdown-body h4,
.markdown-body h5,
.markdown-body h6 {
  margin: 0.9em 0 0.45em;
  color: var(--foreground);
  line-height: 1.3;
}

.markdown-body h1 {
  font-size: 1.55em;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 70%, transparent);
  padding-bottom: 0.25em;
}

.markdown-body h2 {
  font-size: 1.32em;
}

.markdown-body h3 {
  font-size: 1.16em;
}

.markdown-body p {
  margin: 0.45em 0;
}

.markdown-body ul,
.markdown-body ol {
  margin: 0.4em 0;
  padding-left: 1.6em;
  list-style: revert;
}

.markdown-body ul {
  list-style-type: disc;
}

.markdown-body ol {
  list-style-type: decimal;
}

.markdown-body li {
  margin: 0.2em 0;
}

.markdown-body strong {
  color: var(--foreground);
  font-weight: 700;
}

.markdown-body code {
  padding: 0.15em 0.4em;
  border-radius: 5px;
  background: color-mix(in srgb, var(--muted-foreground) 14%, transparent);
  color: var(--accent);
  font-family: "Cascadia Code", "JetBrains Mono", "Consolas", monospace;
  font-size: 0.9em;
}

.markdown-body pre {
  margin: 0.6em 0;
  padding: 10px 12px;
  overflow-x: auto;
  border: 1px solid color-mix(in srgb, var(--border) 70%, transparent);
  border-radius: 9px;
  background: color-mix(in srgb, var(--background) 80%, transparent);
}

.markdown-body pre code {
  padding: 0;
  background: transparent;
  color: var(--foreground);
}

.markdown-body blockquote {
  margin: 0.5em 0;
  padding: 0.3em 0.9em;
  border-left: 3px solid var(--accent);
  color: var(--muted-foreground);
  background: color-mix(in srgb, var(--accent) 7%, transparent);
}

.markdown-body a {
  color: var(--accent);
  text-decoration: underline;
  text-underline-offset: 2px;
}

.markdown-body li input[type="checkbox"] {
  margin: 0 6px 0 0;
  accent-color: var(--accent);
}

.markdown-body table {
  margin: 0.6em 0;
  border-collapse: collapse;
  font-size: 0.95em;
}

.markdown-body th,
.markdown-body td {
  padding: 5px 10px;
  border: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
}

.markdown-body th {
  background: color-mix(in srgb, var(--muted-foreground) 10%, transparent);
  font-weight: 600;
}

.markdown-body hr {
  margin: 0.8em 0;
  border: 0;
  border-top: 1px solid var(--border);
}
</style>
