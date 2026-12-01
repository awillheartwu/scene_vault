<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { LoaderCircle } from "@lucide/vue";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  versionApi,
  type ProjectVersion,
  type ProjectVersionStatus,
} from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  open: boolean;
  projectId: string;
  version: ProjectVersion | null;
}>();

const emit = defineEmits<{
  (event: "update:open", open: boolean): void;
  (event: "saved", version: ProjectVersion): void;
}>();

const isEdit = computed(() => props.version !== null);

const versionLabel = ref("");
const scriptVersion = ref("");
const dialogueCountText = ref("");
const sourceDirectoryName = ref("");
const status = ref<ProjectVersionStatus>("active");
const setActive = ref(true);
const saving = ref(false);
const errorMessage = ref("");

watch(
  () => [props.open, props.version] as const,
  ([open, target]) => {
    if (!open) return;
    errorMessage.value = "";
    if (target) {
      versionLabel.value = target.versionLabel;
      scriptVersion.value = target.scriptVersion ?? "";
      dialogueCountText.value =
        target.dialogueCount !== null && target.dialogueCount !== undefined
          ? String(target.dialogueCount)
          : "";
      sourceDirectoryName.value = target.sourceDirectoryName ?? "";
      status.value = target.status;
      setActive.value = target.isActive;
    } else {
      versionLabel.value = "";
      scriptVersion.value = "";
      dialogueCountText.value = "";
      sourceDirectoryName.value = "";
      status.value = "active";
      setActive.value = true;
    }
  },
  { immediate: true },
);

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
        labelSource: "manual",
        scriptVersion: trimmedScript,
        dialogueCount: parsedDialogue,
        dialogueCountSource: parsedDialogue !== null ? "manual" : null,
        sourceDirectoryName: trimmedDir || null,
        setActive: setActive.value,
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
          />
        </label>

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

        <label class="sv-field">
          <span>来源目录名（可选，仅单层文件夹名）</span>
          <input
            v-model="sourceDirectoryName"
            type="text"
            placeholder="例如 MyGame-0.18-pc"
            :disabled="saving"
          />
        </label>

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
            {{ isEdit ? "保存修改" : "创建版本" }}
          </button>
        </div>
      </form>
    </DialogContent>
  </Dialog>
</template>

<style scoped>
.sv-version-dialog {
  max-width: 520px;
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
