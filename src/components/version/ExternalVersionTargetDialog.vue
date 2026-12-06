<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { AlertTriangle, LoaderCircle, Lock } from "@lucide/vue";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import {
  externalConnectorApi,
  externalVersionTargetLocked,
  externalVersionWork,
  type ExternalConnectorProfile,
  type ProjectExternalBinding,
  type VersionExternalSync,
} from "@/lib/external-connector-api";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  open: boolean;
  projectId: string;
  projectVersionId: string;
  versionLabel: string;
  profile: ExternalConnectorProfile;
  projectDefault: ProjectExternalBinding | null;
  sync: VersionExternalSync | null;
  lockMessage: string;
}>();
const emit = defineEmits<{ "update:open": [open: boolean]; saved: [] }>();

const mode = ref<"default" | "version">("default");
const matchBy = ref<"title" | "slug" | "workId">("title");
const workQuery = ref("");
const versionId = ref("");
const saving = ref(false);
const errorMessage = ref("");
const locked = computed(() => externalVersionTargetLocked(props.sync));
const currentWork = computed(() => externalVersionWork(props.sync, props.projectDefault));

watch(() => props.open, (open) => {
  if (!open) return;
  mode.value = props.sync?.usesVersionWork ? "version" : "default";
  matchBy.value = props.sync?.usesVersionWork || !props.profile.hasSecret ? "workId" : "title";
  workQuery.value = props.sync?.usesVersionWork ? (props.sync.targetWorkId ?? "") : "";
  versionId.value = props.sync?.externalVersionId ?? "";
  errorMessage.value = "";
}, { immediate: true });

async function save() {
  if (locked.value || saving.value) return;
  saving.value = true;
  errorMessage.value = "";
  const { projectId, projectVersionId, profile, projectDefault } = props;
  const targetVersionId = versionId.value.trim() || null;
  try {
    let explicitWorkId: string | null = null;
    let slug: string | null = null;
    let title: string | null = null;
    if (mode.value === "version") {
      const query = workQuery.value.trim();
      if (!query) throw new Error("请输入要单独指定的目标作品");
      if (profile.hasSecret) {
        const matched = await externalConnectorApi.matchWork({ profileId: profile.id, [matchBy.value]: query });
        explicitWorkId = matched.workId;
        slug = matched.workSlug;
        title = matched.titleCn || matched.titleOriginal;
      } else if (matchBy.value === "workId") {
        explicitWorkId = query;
        if (query === props.sync?.targetWorkId) {
          slug = props.sync.targetWorkSlug;
          title = props.sync.targetWorkTitle;
        }
      } else {
        throw new Error("按短名或标题匹配需要此连接器档案的访问令牌");
      }
    }
    const expectedWorkId = explicitWorkId ?? projectDefault?.externalWorkId;
    let resolvedVersionId = targetVersionId;
    if (targetVersionId && profile.hasSecret) {
      const matched = await externalConnectorApi.matchWork({ profileId: profile.id, versionId: targetVersionId });
      if (matched.workId !== expectedWorkId || !matched.canonicalVersionId) {
        throw new Error("该远端版本不属于所选目标作品，请核对版本 ID");
      }
      resolvedVersionId = matched.canonicalVersionId;
    }
    if (props.projectId !== projectId || props.projectVersionId !== projectVersionId || props.profile.id !== profile.id) return;
    await externalConnectorApi.setVersionTarget({
      projectId,
      projectVersionId,
      profileId: profile.id,
      externalWorkId: explicitWorkId,
      externalWorkSlug: slug,
      externalWorkTitle: title,
      externalVersionId: resolvedVersionId,
      expectedProjectDefaultWorkId: projectDefault?.externalWorkId ?? null,
    });
    emit("saved");
    emit("update:open", false);
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Dialog :open="open" @update:open="!saving && emit('update:open', $event)">
    <DialogContent class="sv-target-dialog">
      <DialogTitle>{{ locked ? "版本推送目标（已锁定）" : "更改版本推送目标" }}</DialogTitle>
      <DialogDescription>{{ versionLabel }} · {{ profile.name }}（{{ profile.environmentLabel }}）</DialogDescription>

      <form class="sv-target-form" @submit.prevent="save">
        <div v-if="locked" role="status" class="sv-lock-callout">
          <Lock :size="15" aria-hidden="true" />
          <div>
            <strong>{{ currentWork?.label ?? "原目标待核实" }}</strong>
            <p>{{ lockMessage }}</p>
          </div>
        </div>

        <label class="sv-field">
          <span>目标作品来源</span>
          <select v-model="mode" class="sv-input" :disabled="locked || saving">
            <option value="default">沿用项目默认作品</option>
            <option value="version">仅本版本单独指定作品（改名续作 / 独立重制）</option>
          </select>
        </label>

        <template v-if="!locked && mode === 'version'">
          <div class="sv-match-row">
            <label class="sv-field sv-match-mode">
              <span>查找方式</span>
              <select v-model="matchBy" class="sv-input" :disabled="saving">
                <option value="title">按标题</option>
                <option value="slug">按短名</option>
                <option value="workId">按作品 ID</option>
              </select>
            </label>
            <label class="sv-field sv-match-query">
              <span>目标作品</span>
              <input
                v-model="workQuery"
                class="sv-input"
                placeholder="输入远端作品标题、短名或 ID…"
                required
                :disabled="saving"
              />
            </label>
          </div>
        </template>

        <div v-else-if="!locked" class="sv-default-preview">
          <span>当前项目默认：</span>
          <strong>{{ projectDefault?.externalWorkTitle || projectDefault?.externalWorkId || "尚未在「项目总览」绑定默认作品" }}</strong>
        </div>

        <details class="sv-advanced-box" :open="Boolean(versionId)">
          <summary>高级选项：手动指定远端版本 ID（通常留空）</summary>
          <label class="sv-field">
            <span class="sv-hint">留空时会推送至远端收件箱，由站长采纳时确认对应版本。</span>
            <input
              v-model="versionId"
              class="sv-input"
              placeholder="留空时由远端收件箱确认"
              :disabled="locked || saving"
            />
          </label>
        </details>

        <p v-if="errorMessage" role="alert" class="sv-target-error">
          <AlertTriangle :size="14" aria-hidden="true" />
          <span>{{ errorMessage }}</span>
        </p>

        <div class="sv-target-footer">
          <button type="button" class="secondary-action" :disabled="saving" @click="emit('update:open', false)">
            {{ locked ? "关闭" : "取消" }}
          </button>
          <button v-if="!locked" type="submit" class="primary-action" :disabled="saving">
            <LoaderCircle v-if="saving" :size="14" class="animate-spin" aria-hidden="true" />
            {{ saving ? "正在核对目标…" : "保存目标" }}
          </button>
        </div>
      </form>
    </DialogContent>
  </Dialog>
</template>

<style scoped>
.sv-target-dialog {
  max-width: 500px;
}

.sv-target-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
  margin-top: 12px;
}

.sv-lock-callout {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 10px 12px;
  border: 1px solid color-mix(in srgb, var(--warn) 42%, var(--border));
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--warn) 10%, var(--card));
  font-size: 12.5px;
}

.sv-lock-callout > svg {
  flex: none;
  margin-top: 2px;
  color: var(--warn);
}

.sv-lock-callout strong {
  color: var(--foreground);
}

.sv-lock-callout p {
  margin: 2px 0 0;
  color: var(--muted-foreground);
  line-height: 1.45;
}

.sv-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12.5px;
  color: var(--foreground);
}

.sv-field > span {
  font-weight: 550;
}

.sv-hint {
  color: var(--muted-foreground);
  font-size: 11.5px;
  font-weight: 400;
}

.sv-input {
  min-width: 0;
  height: 36px;
  padding: 0 10px;
  border: 1px solid var(--input);
  border-radius: var(--radius-control);
  background: var(--background);
  color: var(--foreground);
  font-size: 13px;
}

.sv-match-row {
  display: grid;
  grid-template-columns: 112px minmax(0, 1fr);
  gap: 8px;
}

.sv-default-preview {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px;
  padding: 9px 11px;
  border: 1px solid color-mix(in srgb, var(--border) 85%, transparent);
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--secondary) 60%, transparent);
  color: var(--muted-foreground);
  font-size: 12.5px;
}

.sv-default-preview strong {
  color: var(--foreground);
}

.sv-advanced-box {
  padding: 9px 11px;
  border: 1px solid color-mix(in srgb, var(--border) 85%, transparent);
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--secondary) 45%, transparent);
}

.sv-advanced-box summary {
  color: var(--muted-foreground);
  font-size: 12px;
  font-weight: 550;
  cursor: pointer;
}

.sv-advanced-box[open] summary {
  margin-bottom: 8px;
  color: var(--foreground);
}

.sv-target-error {
  display: flex;
  align-items: center;
  gap: 7px;
  margin: 0;
  padding: 8px 10px;
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 12.5px;
}

.sv-target-footer {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 8px;
  border-top: 1px solid color-mix(in srgb, var(--border) 75%, transparent);
}
</style>
