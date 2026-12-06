<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { AlertTriangle, FolderOpen, LoaderCircle, Sparkles } from "@lucide/vue";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { pathFileName, pickDirectory } from "@/lib/capture-api";
import {
  versionApi,
  type ProjectVersion,
  type ProjectVersionStatus,
  type VersionLabelSource,
  type VersionLabelSuggestion,
} from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  open: boolean;
  projectId: string;
  version: ProjectVersion | null;
  dialogueRepresentatives?: ProjectVersion[];
  prefill?: {
    versionLabel?: string | null;
    sourceDirectoryName?: string | null;
    scriptVersion?: string | null;
    setActive?: boolean;
  } | null;
}>();

const emit = defineEmits<{
  (event: "update:open", open: boolean): void;
  (event: "saved", version: ProjectVersion): void;
}>();

const isEdit = computed(() => props.version !== null);

const versionLabel = ref("");
const labelSource = ref<VersionLabelSource>("manual");
const scriptVersion = ref("");
const dialogueCountText = ref("");
const sourceDirectoryName = ref("");
const status = ref<ProjectVersionStatus>("active");
const setActive = ref(true);
const replaceDialogueTotalVersionIds = ref<string[]>([]);
const saving = ref(false);
const errorMessage = ref("");

const suggestion = ref<VersionLabelSuggestion | null>(null);
const suggesting = ref(false);
let suggestTimer: ReturnType<typeof setTimeout> | null = null;
let suggestSeq = 0;

function clearSuggestTimer() {
  if (suggestTimer !== null) {
    clearTimeout(suggestTimer);
    suggestTimer = null;
  }
}

async function runSuggestion() {
  const dir = sourceDirectoryName.value.trim() || null;
  const script = scriptVersion.value.trim() || null;
  if (!dir && !script) {
    suggestion.value = null;
    suggesting.value = false;
    return;
  }
  const seq = ++suggestSeq;
  suggesting.value = true;
  try {
    const result = await versionApi.suggestVersionLabel({
      directoryName: dir,
      scriptVersion: script,
    });
    if (seq !== suggestSeq) return;
    suggestion.value = result;
  } catch {
    if (seq === suggestSeq) {
      suggestion.value = null;
    }
  } finally {
    if (seq === suggestSeq) {
      suggesting.value = false;
    }
  }
}

function scheduleSuggestion() {
  clearSuggestTimer();
  if (!props.open) return;
  suggestTimer = setTimeout(() => {
    void runSuggestion();
  }, 180);
}

const confidenceLabel = computed(() => {
  switch (suggestion.value?.confidence) {
    case "high":
      return "高置信度";
    case "medium":
      return "中置信度";
    case "low":
      return "低置信度";
    default:
      return "";
  }
});

const sourceKindLabel = computed(() => {
  switch (suggestion.value?.labelSource) {
    case "directory":
      return "目录名";
    case "script_version":
      return "脚本版本";
    default:
      return "";
  }
});

const showSuggestionBanner = computed(() => {
  if (!suggestion.value) return false;
  return Boolean(suggestion.value.suggestedLabel || suggestion.value.conflict);
});

function applySuggestedLabel(label: string, source: VersionLabelSource) {
  versionLabel.value = label;
  labelSource.value = source;
}

function onVersionLabelInput() {
  labelSource.value = "manual";
}

async function pickDirectoryName() {
  const picked = await pickDirectory();
  if (!picked) return;
  sourceDirectoryName.value = pathFileName(picked);
}

watch(
  () => [props.open, props.version] as const,
  ([open, target]) => {
    clearSuggestTimer();
    suggestSeq += 1;
    suggestion.value = null;
    if (!open) return;
    errorMessage.value = "";
    replaceDialogueTotalVersionIds.value = [];
    if (target) {
      versionLabel.value = target.versionLabel;
      labelSource.value = target.labelSource;
      scriptVersion.value = target.scriptVersion ?? "";
      dialogueCountText.value =
        target.dialogueCount !== null && target.dialogueCount !== undefined
          ? String(target.dialogueCount)
          : "";
      sourceDirectoryName.value = target.sourceDirectoryName ?? "";
      status.value = target.status;
      setActive.value = target.isActive;
    } else {
      versionLabel.value = props.prefill?.versionLabel?.trim() ?? "";
      labelSource.value = "manual";
      scriptVersion.value = props.prefill?.scriptVersion?.trim() ?? "";
      dialogueCountText.value = "";
      sourceDirectoryName.value = props.prefill?.sourceDirectoryName?.trim() ?? "";
      status.value = "active";
      setActive.value = props.prefill?.setActive ?? true;
    }
    if (sourceDirectoryName.value.trim() || scriptVersion.value.trim()) {
      void runSuggestion();
    }
  },
  { immediate: true },
);

watch([sourceDirectoryName, scriptVersion], () => {
  scheduleSuggestion();
});

onBeforeUnmount(() => {
  clearSuggestTimer();
});

async function submit() {
  const label = versionLabel.value.trim();
  if (!label) {
    errorMessage.value = "请输入版本名称（例如 v0.18 或 Chapter 4: Update 6）";
    return;
  }

  const trimmedDir = sourceDirectoryName.value.trim();
  if (trimmedDir && (trimmedDir.includes("/") || trimmedDir.includes("\\"))) {
    errorMessage.value = "来源目录名仅保留最后一层文件夹名，不能包含路径分隔符";
    return;
  }

  const rawDialogue = dialogueCountText.value.trim();
  let parsedDialogue: number | null = null;
  if (rawDialogue !== "") {
    if (!/^\d+$/.test(rawDialogue)) {
      errorMessage.value = "对话块数量必须为非负整数，或留空表示未知";
      return;
    }
    parsedDialogue = Number.parseInt(rawDialogue, 10);
  }

  const trimmedScript = scriptVersion.value.trim() || null;

  saving.value = true;
  errorMessage.value = "";
  try {
    let saved: ProjectVersion;
    if (props.version) {
      const dialogueChanged = parsedDialogue !== props.version.dialogueCount;
      saved = await versionApi.updateVersion({
        projectId: props.projectId,
        versionId: props.version.id,
        versionLabel: label,
        scriptVersion: trimmedScript,
        dialogueCount: parsedDialogue,
        dialogueCountSource:
          parsedDialogue === null
            ? null
            : dialogueChanged
              ? "manual"
              : (props.version.dialogueCountSource ?? "manual"),
        sourceDirectoryName: trimmedDir || null,
        status: status.value,
      });
    } else {
      saved = await versionApi.createVersion({
        projectId: props.projectId,
        versionLabel: label,
        labelSource: labelSource.value,
        scriptVersion: trimmedScript,
        dialogueCount: parsedDialogue,
        dialogueCountSource: parsedDialogue !== null ? "manual" : null,
        sourceDirectoryName: trimmedDir || null,
        setActive: setActive.value,
        replaceDialogueTotalVersionIds: replaceDialogueTotalVersionIds.value,
      });
    }
    emit("saved", saved);
    emit("update:open", false);
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="sv-version-dialog">
      <DialogTitle>{{ isEdit ? "编辑版本" : "新建游戏版本" }}</DialogTitle>
      <DialogDescription>
        {{
          isEdit
            ? "修改展示信息不会更改不可变版本 ID，也不会覆盖已有截图的历史归属。"
            : "独立于本机安装目录记录游戏发行版；移除旧安装包后，本版本历史与归档图仍完整保留。"
        }}
      </DialogDescription>

      <div v-if="errorMessage" class="sv-version-dialog-error" role="alert">
        {{ errorMessage }}
      </div>

      <form class="sv-version-form" @submit.prevent="submit">
        <label class="sv-field">
          <span>版本名称 <em>*</em></span>
          <input
            v-model="versionLabel"
            type="text"
            placeholder="例如 v0.18、Chapter 4: Update 6"
            :disabled="saving"
            autofocus
            @input="onVersionLabelInput"
          />
        </label>

        <div
          v-if="showSuggestionBanner && suggestion"
          class="sv-suggest-banner"
          :class="{ conflict: suggestion.conflict }"
          role="status"
        >
          <div class="sv-suggest-head">
            <AlertTriangle v-if="suggestion.conflict" :size="15" />
            <Sparkles v-else :size="15" />
            <span v-if="suggestion.conflict">
              目录名提取（<strong>{{ suggestion.directoryCandidate }}</strong>）与脚本版本（<strong>{{ suggestion.scriptCandidate }}</strong>）不一致，请确认以哪个为准
            </span>
            <span v-else>
              推荐版本名：<strong>{{ suggestion.suggestedLabel }}</strong>
              <small v-if="sourceKindLabel || confidenceLabel">
                （{{ [sourceKindLabel, confidenceLabel].filter(Boolean).join(" · ") }}）
              </small>
            </span>
          </div>
          <div class="sv-suggest-actions">
            <template v-if="suggestion.conflict">
              <button
                v-if="suggestion.directoryCandidate"
                type="button"
                class="sv-suggest-btn"
                :disabled="saving"
                @click="applySuggestedLabel(suggestion.directoryCandidate, 'directory')"
              >
                采用目录名 {{ suggestion.directoryCandidate }}
              </button>
              <button
                v-if="suggestion.scriptCandidate"
                type="button"
                class="sv-suggest-btn"
                :disabled="saving"
                @click="applySuggestedLabel(suggestion.scriptCandidate, 'script_version')"
              >
                采用脚本 {{ suggestion.scriptCandidate }}
              </button>
            </template>
            <button
              v-else-if="suggestion.suggestedLabel && versionLabel.trim() !== suggestion.suggestedLabel"
              type="button"
              class="sv-suggest-btn"
              :disabled="saving"
              @click="
                applySuggestedLabel(
                  suggestion.suggestedLabel,
                  suggestion.labelSource ?? 'directory',
                )
              "
            >
              采用建议
            </button>
            <span
              v-else-if="suggestion.suggestedLabel && versionLabel.trim() === suggestion.suggestedLabel"
              class="sv-suggest-applied"
            >
              已匹配
            </span>
          </div>
        </div>

        <div class="sv-field-grid">
          <label class="sv-field">
            <span>脚本版本（可选）</span>
            <input
              v-model="scriptVersion"
              type="text"
              placeholder="例如 0.18.2（独立于引擎版本）"
              :disabled="saving"
            />
          </label>

          <label class="sv-field">
            <span>原文对话块数（可选）</span>
            <input
              v-model="dialogueCountText"
              type="text"
              inputmode="numeric"
              placeholder="留空表示未知"
              :disabled="saving"
            />
          </label>
        </div>

        <div class="sv-field">
          <div class="sv-field-label-row">
            <span>来源目录名（可选，仅单层文件夹名，用于自动推断版本名）</span>
            <button
              type="button"
              class="sv-dir-pick-btn"
              :disabled="saving"
              @click="pickDirectoryName"
            >
              <FolderOpen :size="13" />选文件夹提取
            </button>
          </div>
          <input
            v-model="sourceDirectoryName"
            type="text"
            placeholder="例如 MyGame-0.18-pc"
            :disabled="saving"
          />
          <small v-if="suggesting" class="sv-field-hint">正在分析版本名候选…</small>
        </div>

        <label v-if="isEdit" class="sv-field">
          <span>版本状态</span>
          <select v-model="status" :disabled="saving">
            <option value="active">正常使用</option>
            <option value="archived">只读归档保留</option>
          </select>
        </label>

        <label v-else class="sv-checkbox">
          <input v-model="setActive" type="checkbox" :disabled="saving" />
          <span>创建后设为当前活跃版本（新会话默认归属此版本）</span>
        </label>

        <details v-if="!isEdit && dialogueRepresentatives?.length" class="sv-replace-box">
          <summary>用新版本替换参与合计的旧版本</summary>
          <p class="sv-field-hint">勾选要替换的旧包。创建时将新包加入合计，保留旧版本记录。</p>
          <div class="sv-replace-list">
            <label v-for="old in dialogueRepresentatives" :key="old.id" class="sv-replace-item">
              <input v-model="replaceDialogueTotalVersionIds" type="checkbox" :value="old.id" :disabled="saving" />
              <span class="sv-replace-label">{{ old.versionLabel }}</span>
              <span class="sv-replace-count">
                {{ old.dialogueCount === null ? "尚未测量" : `${old.dialogueCount.toLocaleString()} 条` }}
              </span>
            </label>
          </div>
        </details>

        <div class="sv-dialog-actions">
          <button
            type="button"
            class="secondary-action"
            :disabled="saving"
            @click="emit('update:open', false)"
          >
            取消
          </button>
          <button type="submit" class="primary-action" :disabled="saving">
            <LoaderCircle v-if="saving" :size="15" class="animate-spin" />
            {{ isEdit ? "保存修改" : replaceDialogueTotalVersionIds.length ? "创建并替换" : "创建版本" }}
          </button>
        </div>
      </form>
    </DialogContent>
  </Dialog>
</template>

<style scoped>
.sv-version-dialog {
  max-width: 540px;
}

.sv-replace-box {
  padding: 10px 12px;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--secondary) 55%, transparent);
}

.sv-replace-box summary {
  color: var(--foreground);
  font-size: 13px;
  font-weight: 600;
  cursor: pointer;
}

.sv-replace-box[open] summary {
  margin-bottom: 6px;
}

.sv-replace-list {
  display: grid;
  gap: 6px;
  margin-top: 8px;
}

.sv-replace-item {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 8px;
  padding: 6px 9px;
  border: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
  border-radius: 8px;
  background: var(--card);
  font-size: 12.5px;
  cursor: pointer;
}

.sv-replace-label {
  overflow: hidden;
  color: var(--foreground);
  font-weight: 550;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sv-replace-count {
  color: var(--muted-foreground);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.sv-version-dialog-error {
  margin-top: 10px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 13px;
}

.sv-version-form {
  display: flex;
  flex-direction: column;
  gap: 14px;
  margin-top: 14px;
}

.sv-suggest-banner {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--primary) 35%, var(--border));
  background: color-mix(in srgb, var(--primary) 8%, var(--card));
  font-size: 12.5px;
  color: var(--foreground);
}

.sv-suggest-banner.conflict {
  border-color: color-mix(in srgb, var(--warn) 50%, var(--border));
  background: color-mix(in srgb, var(--warn) 10%, var(--card));
}

.sv-suggest-head {
  display: flex;
  align-items: flex-start;
  gap: 7px;
  line-height: 1.45;
}

.sv-suggest-head small {
  color: var(--muted-foreground);
}

.sv-suggest-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.sv-suggest-btn {
  padding: 4px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--card);
  color: var(--foreground);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}

.sv-suggest-btn:hover:not(:disabled) {
  border-color: var(--primary);
  color: var(--primary);
}

.sv-suggest-applied {
  font-size: 11.5px;
  color: var(--ok);
  font-weight: 600;
}

.sv-field-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
}

.sv-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 13px;
  color: var(--muted-foreground);
}

.sv-field-label-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.sv-dir-pick-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--secondary);
  color: var(--foreground);
  font-size: 11.5px;
  cursor: pointer;
  white-space: nowrap;
}

.sv-dir-pick-btn:hover:not(:disabled) {
  border-color: var(--primary);
  color: var(--primary);
}

.sv-field-hint {
  font-size: 11.5px;
  color: var(--muted-foreground);
}

.sv-field em {
  color: var(--destructive);
  font-style: normal;
}

.sv-field input,
.sv-field select {
  height: 36px;
  padding: 0 10px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--background);
  color: var(--foreground);
  font-size: 13px;
}

.sv-checkbox {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  color: var(--foreground);
  cursor: pointer;
}

.sv-dialog-actions {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
  margin-top: 6px;
}
</style>
