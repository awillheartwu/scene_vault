<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { TriangleAlert, X } from "@lucide/vue";
import NoteEditorPanel from "@/components/notes/NoteEditorPanel.vue";
import { useTauriEventListeners } from "@/composables/useTauriEventListeners";
import { captureApi, type ProjectNote } from "@/lib/capture-api";
import { versionApi, type ProjectVersion } from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";

defineProps<{ embedded?: boolean }>();

type NoteEditorInstance = InstanceType<typeof NoteEditorPanel>;

const panelRef = ref<NoteEditorInstance | null>(null);
const projectId = ref("");
const projectName = ref("");
const versions = ref<ProjectVersion[]>([]);
const selectedVersionId = ref<string | null>(null);
const currentNote = ref<ProjectNote | null>(null);
const autoSaveNotes = ref(true);
const errorMessage = ref("");

const { listen, isActive } = useTauriEventListeners();

const syncOk = computed(() => currentNote.value?.status === "synced");
const hasIssue = computed(
  () =>
    currentNote.value?.status === "conflict" ||
    currentNote.value?.status === "failed",
);

function resolveProjectId(): string {
  return localStorage.getItem("scene-vault.capture.project") || "";
}

async function loadContext(preserveSelectedVersion = false): Promise<boolean> {
  if (!isActive()) return false;
  const nextProjectId = resolveProjectId();
  if (!nextProjectId) {
    if (projectId.value && panelRef.value?.dirty) {
      const canLeave = await panelRef.value.confirmLeaveScope();
      if (!canLeave) return false;
    }
    projectId.value = "";
    projectName.value = "";
    versions.value = [];
    selectedVersionId.value = null;
    errorMessage.value = "还没有选择项目，请先在主窗口的捕获页选择一个项目。";
    return true;
  }

  const projectChanged = nextProjectId !== projectId.value;
  if (projectChanged && projectId.value && panelRef.value?.dirty) {
    const canLeave = await panelRef.value.confirmLeaveScope();
    if (!canLeave) return false;
  }
  errorMessage.value = "";
  try {
    const [projects, appSettings, overview] = await Promise.all([
      captureApi.listProjects(),
      captureApi.getAppSettings().catch(() => null),
      versionApi.getOverview(nextProjectId).catch(() => null),
    ]);
    if (!isActive()) return false;
    const found = projects.find((project) => project.id === nextProjectId);
    if (!found) {
      if (projectId.value && panelRef.value?.dirty) {
        const canLeave = await panelRef.value.confirmLeaveScope();
        if (!canLeave) return false;
      }
      projectId.value = "";
      projectName.value = "";
      versions.value = [];
      selectedVersionId.value = null;
      errorMessage.value = "项目不存在或已被删除，请在主窗口的捕获页重新选择项目。";
      return true;
    }

    if (appSettings) autoSaveNotes.value = appSettings.autoSaveNotes;
    const nextVersions = overview?.versions.map((entry) => entry.version) ?? [];
    let nextSelectedVersionId = selectedVersionId.value;
    if (projectChanged || !preserveSelectedVersion) {
      nextSelectedVersionId = overview?.activeVersionId ?? null;
    } else if (
      selectedVersionId.value &&
      !nextVersions.some((v) => v.id === selectedVersionId.value)
    ) {
      nextSelectedVersionId = overview?.activeVersionId ?? null;
    }

    if (
      !projectChanged &&
      nextSelectedVersionId !== selectedVersionId.value &&
      panelRef.value?.dirty
    ) {
      const canLeave = await panelRef.value.confirmLeaveScope();
      if (!canLeave) return false;
    }

    projectName.value = found.name;
    versions.value = nextVersions;
    selectedVersionId.value = nextSelectedVersionId;
    projectId.value = nextProjectId;
    return true;
  } catch (error) {
    if (isActive()) errorMessage.value = describeError(error);
    return false;
  }
}

function onWindowBlur() {
  if (autoSaveNotes.value) {
    void panelRef.value?.saveIfDirty();
  }
}

async function close() {
  if (autoSaveNotes.value) {
    await panelRef.value?.saveIfDirty();
  }
  try {
    await getCurrentWindow().hide();
  } catch {
    window.close();
  }
}

function onKeydown(event: KeyboardEvent) {
  if (event.target instanceof HTMLTextAreaElement) return;
  if (event.key === "Escape") {
    void close();
  }
}

onMounted(async () => {
  document.body.style.minWidth = "0";
  window.addEventListener("keydown", onKeydown);
  window.addEventListener("blur", onWindowBlur);
  try {
    await listen("note:refresh", async () => {
      const updated = await loadContext(true);
      if (!updated) return;
      if (panelRef.value?.dirty) {
        await panelRef.value.refreshFromDisk();
      } else {
        await panelRef.value?.reload();
      }
    });
  } catch {
    // Browser previews do not expose the Tauri event bridge.
  }
  if (isActive()) await loadContext(false);
});

onBeforeUnmount(() => {
  document.body.style.minWidth = "";
  window.removeEventListener("keydown", onKeydown);
  window.removeEventListener("blur", onWindowBlur);
});

// Expose saveIfDirty so PopupWorkbench can auto-save when switching tabs.
defineExpose({
  saveIfDirty: () => {
    void panelRef.value?.saveIfDirty();
  },
});
</script>

<template>
  <section class="note-page" :class="{ embedded }">
    <header v-if="!embedded" class="note-header" data-tauri-drag-region="deep">
      <div class="note-title" data-tauri-drag-region="deep">
        <span
          class="note-dot"
          :class="{ synced: syncOk, issue: hasIssue }"
        />
        <strong>随记</strong>
        <span class="note-project">{{ projectName || "未选择项目" }}</span>
      </div>
      <div class="note-header-actions">
        <button type="button" class="note-icon" aria-label="关闭" @click="close">
          <X :size="16" />
        </button>
      </div>
    </header>

    <div v-if="errorMessage" class="note-error" role="alert">
      <TriangleAlert :size="15" />{{ errorMessage }}
    </div>

    <div class="note-body">
      <NoteEditorPanel
        v-if="projectId"
        ref="panelRef"
        :project-id="projectId"
        v-model:project-version-id="selectedVersionId"
        :versions="versions"
        compact
        fill-height
        @note-changed="currentNote = $event"
      />
    </div>
  </section>
</template>

<style scoped>
.note-page {
  display: flex;
  width: 100%;
  height: 100vh;
  flex-direction: column;
  background: var(--bg-gradient);
  color: var(--foreground);
  user-select: none;
}

.note-page.embedded {
  height: 100%;
}

.note-header {
  display: flex;
  height: 46px;
  flex: none;
  align-items: center;
  justify-content: space-between;
  padding: 0 10px 0 14px;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 72%, transparent);
  background: color-mix(in srgb, var(--sidebar) 72%, transparent);
  backdrop-filter: var(--panel-blur);
}

.note-title {
  display: flex;
  min-width: 0;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
}

.note-title strong {
  flex: none;
  font-weight: 700;
  letter-spacing: 0.04em;
}

.note-project {
  overflow: hidden;
  color: var(--muted-foreground);
  font-size: 11.5px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.note-dot {
  width: 8px;
  height: 8px;
  flex: none;
  border-radius: 50%;
  background: var(--warn);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--warn) 18%, transparent);
}

.note-dot.synced {
  background: var(--ok);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 18%, transparent);
}

.note-dot.issue {
  background: var(--destructive);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--destructive) 18%, transparent);
}

.note-header-actions {
  display: flex;
  flex: none;
  margin-left: auto;
  gap: 2px;
}

.note-icon {
  display: grid;
  width: 36px;
  height: 36px;
  place-items: center;
  border: 1px solid transparent;
  border-radius: 9px;
  background: transparent;
  color: var(--muted-foreground);
  cursor: pointer;
}

.note-icon:hover {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--foreground);
}

.note-error {
  display: flex;
  flex: none;
  align-items: center;
  gap: 8px;
  margin: 10px 12px 0;
  padding: 8px 11px;
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  border-radius: 10px;
  background: color-mix(in srgb, var(--destructive) 12%, var(--card));
  color: var(--destructive);
  font-size: 11.5px;
  line-height: 1.5;
}

.note-body {
  display: flex;
  flex: 1;
  min-height: 0;
  padding: 12px;
}
</style>
