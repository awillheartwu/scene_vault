<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { Check, ExternalLink, Layers, LoaderCircle, Plus } from "@lucide/vue";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import VersionEditDialog from "@/components/version/VersionEditDialog.vue";
import { formatPlayDurationShort } from "@/lib/play-session-api";
import { toast } from "@/lib/toast";
import {
  formatArchiveBytes,
  versionApi,
  type ProjectVersion,
  type ProjectVersionOverview,
} from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  projectId: string;
  disabled?: boolean;
}>();

const emit = defineEmits<{
  (event: "active-changed", versionId: string | null): void;
  (
    event: "overview-loaded",
    payload: {
      activeVersionId: string | null;
      activeVersionLabel: string | null;
      versionLabels: Record<string, string>;
    },
  ): void;
}>();

const router = useRouter();
const overview = ref<ProjectVersionOverview | null>(null);
const loading = ref(false);
const saving = ref(false);
const dialogOpen = ref(false);
const createOpen = ref(false);
let requestId = 0;

const activeVersionId = computed(() => overview.value?.activeVersionId ?? null);
const activeVersionLabel = computed(() => {
  const id = activeVersionId.value;
  if (!id) return null;
  return (
    overview.value?.versions.find((entry) => entry.version.id === id)?.version
      .versionLabel ?? null
  );
});

const triggerTitle = computed(() =>
  activeVersionLabel.value
    ? `当前版本：${activeVersionLabel.value}（点击切换或管理版本）`
    : "选择或管理游戏版本",
);

function emitOverview(next: ProjectVersionOverview | null) {
  const activeId = next?.activeVersionId ?? null;
  const versionLabels: Record<string, string> = {};
  for (const entry of next?.versions ?? []) {
    versionLabels[entry.version.id] = entry.version.versionLabel;
  }
  const activeLabel = activeId ? (versionLabels[activeId] ?? null) : null;
  emit("active-changed", activeId);
  emit("overview-loaded", {
    activeVersionId: activeId,
    activeVersionLabel: activeLabel,
    versionLabels,
  });
}

async function load() {
  const current = ++requestId;
  if (!props.projectId) {
    overview.value = null;
    emitOverview(null);
    return;
  }
  loading.value = true;
  try {
    const next = await versionApi.getOverview(props.projectId);
    if (current !== requestId) return;
    overview.value = next;
    emitOverview(next);
  } catch {
    if (current === requestId) {
      overview.value = null;
      emitOverview(null);
    }
  } finally {
    if (current === requestId) loading.value = false;
  }
}

async function selectVersion(versionId: string | null) {
  if (!props.projectId || saving.value) return;
  if (versionId === activeVersionId.value) {
    dialogOpen.value = false;
    return;
  }
  saving.value = true;
  try {
    await versionApi.setActiveVersion(props.projectId, versionId);
    await load();
    const label = versionId
      ? overview.value?.versions.find((entry) => entry.version.id === versionId)?.version
          .versionLabel
      : null;
    toast.success(label ? `当前版本已切换为「${label}」` : "已取消当前活跃版本");
    dialogOpen.value = false;
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    saving.value = false;
  }
}

function openDialog() {
  if (!props.projectId || props.disabled) return;
  dialogOpen.value = true;
  void load();
}

function openCreate() {
  createOpen.value = true;
}

function onCreated(version: ProjectVersion) {
  toast.success(`已创建版本「${version.versionLabel}」`);
  void load();
}

function openVersionsPage() {
  dialogOpen.value = false;
  void router.push({
    path: "/versions",
    query: props.projectId ? { projectId: props.projectId } : {},
  });
}

watch(
  () => props.projectId,
  () => {
    dialogOpen.value = false;
    emitOverview(null);
    void load();
  },
  { immediate: true },
);

defineExpose({ openDialog });
</script>

<template>
  <button
    type="button"
    class="icon-button version-trigger-btn"
    :class="{ active: Boolean(activeVersionLabel) }"
    :disabled="disabled || !projectId"
    :aria-label="triggerTitle"
    :title="triggerTitle"
    aria-haspopup="dialog"
    @click="openDialog"
  >
    <Layers :size="18" aria-hidden="true" />
    <span v-if="activeVersionLabel" class="version-trigger-dot" aria-hidden="true" />
  </button>

  <Dialog v-model:open="dialogOpen">
    <DialogContent class="sv-version-picker-dialog">
      <DialogTitle>当前游戏版本</DialogTitle>
      <DialogDescription>
        选择本次捕获会话与游戏启动默认归属的版本；切换版本不会修改历史截图归属。
      </DialogDescription>

      <div v-if="loading && !overview" class="sv-version-picker-loading">
        <LoaderCircle :size="18" class="animate-spin" />正在加载版本列表…
      </div>

      <div v-else class="sv-version-picker-list" role="radiogroup" aria-label="游戏版本列表">
        <button
          type="button"
          role="radio"
          class="sv-version-option"
          :class="{ selected: activeVersionId === null }"
          :aria-checked="activeVersionId === null"
          :disabled="saving"
          @click="selectVersion(null)"
        >
          <div class="sv-version-option-main">
            <strong>不指定当前版本</strong>
            <span>新会话截图与游玩记录将暂归入「未归属版本」</span>
          </div>
          <Check v-if="activeVersionId === null" :size="16" class="sv-version-check" />
        </button>

        <button
          v-for="entry in overview?.versions ?? []"
          :key="entry.version.id"
          type="button"
          role="radio"
          class="sv-version-option"
          :class="{ selected: activeVersionId === entry.version.id }"
          :aria-checked="activeVersionId === entry.version.id"
          :disabled="saving"
          @click="selectVersion(entry.version.id)"
        >
          <div class="sv-version-option-main">
            <div class="sv-version-option-head">
              <strong>{{ entry.version.versionLabel }}</strong>
              <span v-if="entry.version.isActive" class="sv-version-tag active">当前</span>
              <span v-if="entry.version.status === 'archived'" class="sv-version-tag muted">
                归档
              </span>
            </div>
            <span>
              {{ entry.archivedCaptureCount }} 张已归档 · {{ formatArchiveBytes(entry.archivedBytes) }}
              <template v-if="entry.totalEffectivePlaySeconds > 0">
                · 游玩 {{ formatPlayDurationShort(entry.totalEffectivePlaySeconds) }}
              </template>
            </span>
          </div>
          <Check
            v-if="activeVersionId === entry.version.id"
            :size="16"
            class="sv-version-check"
          />
        </button>

        <p v-if="!(overview?.versions.length)" class="sv-version-empty">
          该项目还没有版本记录，点击下方「新建版本」开始按发行版归档。
        </p>
      </div>

      <div class="sv-version-picker-footer">
        <button
          type="button"
          class="primary-action"
          :disabled="saving || !projectId"
          @click="openCreate"
        >
          <Plus :size="15" />新建版本
        </button>
        <button
          type="button"
          class="secondary-action"
          @click="openVersionsPage"
        >
          <ExternalLink :size="14" />前往版本页
        </button>
        <button
          type="button"
          class="secondary-action sv-picker-close"
          @click="dialogOpen = false"
        >
          关闭
        </button>
      </div>
    </DialogContent>
  </Dialog>

  <VersionEditDialog
    v-model:open="createOpen"
    :project-id="projectId"
    :version="null"
    @saved="onCreated"
  />
</template>

<style scoped>
.version-trigger-btn {
  position: relative;
}

.version-trigger-btn.active {
  border-color: color-mix(in srgb, var(--accent) 48%, var(--capture-border, var(--border)));
  color: var(--accent);
}

.version-trigger-dot {
  position: absolute;
  top: 6px;
  right: 6px;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 0 0 2px var(--card);
}

.sv-version-picker-dialog {
  max-width: 480px;
}

.sv-version-picker-loading {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 28px 0;
  color: var(--muted-foreground);
  font-size: 13px;
}

.sv-version-picker-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 320px;
  margin-top: 14px;
  padding-right: 2px;
  overflow-y: auto;
}

.sv-version-option {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  background: var(--background);
  color: var(--foreground);
  text-align: left;
  cursor: pointer;
  transition: border-color var(--motion-fast), background-color var(--motion-fast);
}

.sv-version-option:hover:not(:disabled) {
  border-color: color-mix(in srgb, var(--accent) 48%, var(--border));
  background: color-mix(in srgb, var(--accent) 6%, var(--background));
}

.sv-version-option.selected {
  border-color: var(--accent);
  background: color-mix(in srgb, var(--accent) 12%, var(--card));
}

.sv-version-option-main {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  flex: 1;
}

.sv-version-option-head {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.sv-version-option-main strong {
  font-size: 13px;
  color: var(--foreground);
}

.sv-version-option-main span {
  font-size: 11.5px;
  color: var(--muted-foreground);
}

.sv-version-tag {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
}

.sv-version-tag.active {
  background: color-mix(in srgb, var(--accent) 18%, transparent);
  color: var(--accent);
}

.sv-version-tag.muted {
  background: var(--muted);
  color: var(--muted-foreground);
}

.sv-version-check {
  flex: none;
  color: var(--accent);
}

.sv-version-empty {
  margin: 4px 0;
  padding: 12px;
  border: 1px dashed var(--border);
  border-radius: var(--radius-control);
  color: var(--muted-foreground);
  font-size: 12px;
  text-align: center;
}

.sv-version-picker-footer {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 16px;
}

.sv-picker-close {
  margin-left: auto;
}
</style>
