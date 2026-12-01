<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { Layers, Plus } from "@lucide/vue";
import VersionEditDialog from "@/components/version/VersionEditDialog.vue";
import {
  versionApi,
  type ProjectVersion,
  type ProjectVersionOverview,
} from "@/lib/version-api";
import { toast } from "@/lib/toast";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  projectId: string;
  disabled?: boolean;
}>();

const emit = defineEmits<{
  (event: "active-changed", versionId: string | null): void;
}>();

const router = useRouter();
const overview = ref<ProjectVersionOverview | null>(null);
const loading = ref(false);
const createOpen = ref(false);
let requestId = 0;

const activeVersionId = computed(() => overview.value?.activeVersionId ?? "");

async function load() {
  const current = ++requestId;
  if (!props.projectId) {
    overview.value = null;
    emit("active-changed", null);
    return;
  }
  loading.value = true;
  try {
    const next = await versionApi.getOverview(props.projectId);
    if (current !== requestId) return;
    overview.value = next;
    emit("active-changed", next.activeVersionId);
  } catch {
    if (current === requestId) {
      overview.value = null;
      emit("active-changed", null);
    }
  } finally {
    if (current === requestId) loading.value = false;
  }
}

async function onSelectChange(event: Event) {
  if (!props.projectId) return;
  const value = (event.target as HTMLSelectElement).value || null;
  try {
    await versionApi.setActiveVersion(props.projectId, value);
    await load();
  } catch (error) {
    toast.error(describeError(error));
  }
}

function onCreated(version: ProjectVersion) {
  toast.success(`已创建版本「${version.versionLabel}」`);
  void load();
}

function openVersionsPage() {
  void router.push({ path: "/versions", query: props.projectId ? { projectId: props.projectId } : {} });
}

watch(() => props.projectId, () => void load(), { immediate: true });
</script>

<template>
  <div v-if="projectId" class="capture-version-bar" aria-label="当前版本">
    <Layers :size="15" class="capture-version-icon" aria-hidden="true" />
    <span class="capture-version-label">当前版本</span>
    <select
      class="capture-version-select"
      :value="activeVersionId"
      :disabled="disabled || loading"
      aria-label="切换当前版本"
      @change="onSelectChange"
    >
      <option value="">未指定版本</option>
      <option
        v-for="item in overview?.versions ?? []"
        :key="item.version.id"
        :value="item.version.id"
      >
        {{ item.version.versionLabel }}{{ item.version.status === "archived" ? "（已归档）" : "" }}
      </option>
    </select>
    <button
      type="button"
      class="capture-version-btn"
      :disabled="disabled"
      title="新建版本"
      @click="createOpen = true"
    >
      <Plus :size="14" />新建
    </button>
    <button
      type="button"
      class="capture-version-btn"
      title="前往版本复盘页"
      @click="openVersionsPage"
    >
      管理
    </button>

    <VersionEditDialog
      v-model:open="createOpen"
      :project-id="projectId"
      :version="null"
      @saved="onCreated"
    />
  </div>
</template>

<style scoped>
.capture-version-bar {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 8px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--card);
  font-size: 12px;
}

.capture-version-icon {
  color: var(--primary);
  flex-shrink: 0;
}

.capture-version-label {
  color: var(--muted-foreground);
  white-space: nowrap;
}

.capture-version-select {
  height: 26px;
  max-width: 180px;
  padding: 0 6px;
  border-radius: 6px;
  border: 1px solid var(--input);
  background: var(--background);
  color: var(--foreground);
  font-size: 12px;
}

.capture-version-btn {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 26px;
  padding: 0 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--secondary);
  color: var(--foreground);
  font-size: 12px;
  cursor: pointer;
}

.capture-version-btn:hover:not(:disabled) {
  border-color: var(--primary);
  color: var(--primary);
}

.capture-version-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
