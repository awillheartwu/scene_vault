<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { AlertCircle, Check, Layers, LoaderCircle, MessageSquare, Trash2 } from "@lucide/vue";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { dialogueSourceLabel, type ProjectVersion } from "@/lib/version-api";

const props = defineProps<{
  open: boolean;
  versions: ProjectVersion[];
  currentVersion: ProjectVersion | null;
  selectedIds: string[] | null;
  works: Record<string, { id: string; label: string }>;
  saving: boolean;
}>();

const emit = defineEmits<{
  "update:open": [open: boolean];
  save: [ids: string[] | null];
}>();

const draftIds = ref<string[]>([]);

watch(
  () => props.open,
  (open) => {
    if (!open) return;
    draftIds.value = [...(props.selectedIds ?? [])];
  },
  { immediate: true },
);

const isEnabled = computed(() => props.selectedIds !== null);

const selectedVersions = computed(() => {
  const chosen = new Set(draftIds.value);
  return props.versions.filter((version) => chosen.has(version.id));
});

const missingVersions = computed(() =>
  selectedVersions.value.filter((version) => version.dialogueCount === null),
);

function subtotal(list: ProjectVersion[]) {
  return list.reduce((sum, version) => sum + (version.dialogueCount ?? 0), 0);
}

function countLabel(count: number | null) {
  return count === null ? "尚未测量" : `${count.toLocaleString()} 条`;
}

const totalCount = computed(() => subtotal(selectedVersions.value));

const workGroups = computed(() => {
  const bound = new Map<string, { id: string; label: string; versions: ProjectVersion[] }>();
  const unbound: ProjectVersion[] = [];
  for (const version of selectedVersions.value) {
    const work = props.works[version.id];
    if (work) {
      const group = bound.get(work.id) ?? { ...work, versions: [] };
      group.versions.push(version);
      bound.set(work.id, group);
    } else {
      unbound.push(version);
    }
  }
  const groups = [...bound.values()];
  if (unbound.length) groups.push({ id: "", label: "未绑定作品", versions: unbound });
  return groups.length > 1 ? groups : [];
});

function isChecked(id: string) {
  return draftIds.value.includes(id);
}

function submit() {
  if (props.saving || !draftIds.value.length) return;
  emit("save", [...draftIds.value]);
}
</script>

<template>
  <Dialog :open="open" @update:open="!saving && emit('update:open', $event)">
    <DialogContent class="sv-dialogue-dialog">
      <DialogTitle>配置对话数合计</DialogTitle>
      <DialogDescription>
        勾选内容互不重叠的代表包进行本地汇总；推送外站时仍按单个发行包计数。
      </DialogDescription>

      <div class="sv-dialogue-summary" aria-label="对话数合计">
        <div class="sv-summary-cell">
          <span class="sv-summary-label">
            <MessageSquare :size="13" aria-hidden="true" />
            当前发行包<template v-if="currentVersion"> · {{ currentVersion.versionLabel }}</template>
          </span>
          <strong class="sv-summary-value">
            {{ currentVersion ? countLabel(currentVersion.dialogueCount) : "未选择" }}
          </strong>
        </div>

        <div class="sv-summary-divider" aria-hidden="true" />

        <div class="sv-summary-cell sv-summary-cell--accent">
          <span class="sv-summary-label">
            <Layers :size="13" aria-hidden="true" />
            已选合计
            <span v-if="selectedVersions.length && missingVersions.length" class="sv-subtotal-badge">已知小计</span>
          </span>
          <strong class="sv-summary-value sv-summary-value--accent">
            {{ selectedVersions.length ? countLabel(totalCount) : "未选择" }}
          </strong>
        </div>
      </div>

      <ul v-if="workGroups.length" class="sv-work-groups" aria-label="按目标作品小计">
        <li v-for="group in workGroups" :key="group.id" class="sv-work-chip">
          <span class="sv-work-chip-name">{{ group.label }}</span>
          <strong>{{ countLabel(subtotal(group.versions)) }}</strong>
          <small v-if="group.versions.some((version) => version.dialogueCount === null)">（已知小计）</small>
        </li>
      </ul>

      <p v-if="missingVersions.length" role="status" class="sv-missing-callout">
        <AlertCircle :size="14" aria-hidden="true" />
        <span>
          未测版本 · {{ missingVersions.map((version) => version.versionLabel).join("、") }}（暂按已知小计显示）
        </span>
      </p>

      <form class="sv-dialogue-form" @submit.prevent="submit">
        <div class="sv-list-head">
          <span>选择代表包（已选 {{ draftIds.length }} / {{ versions.length }}）</span>
          <button
            v-if="draftIds.length"
            type="button"
            class="sv-text-btn"
            :disabled="saving"
            @click="draftIds = []"
          >
            清空勾选
          </button>
        </div>

        <p v-if="!versions.length" class="sv-empty-list">创建发行版本后即可选择代表包。</p>

        <div v-else class="sv-version-list" aria-label="组成清单">
          <label
            v-for="version in versions"
            :key="version.id"
            class="sv-version-option"
            :class="{
              checked: isChecked(version.id),
              missing: version.dialogueCount === null,
            }"
          >
            <input
              v-model="draftIds"
              type="checkbox"
              class="sv-native-check"
              :value="version.id"
              :disabled="saving"
            />
            <span class="sv-check-box" aria-hidden="true">
              <Check v-if="isChecked(version.id)" :size="12" :stroke-width="3" />
            </span>

            <span class="sv-option-main">
              <span class="sv-option-title-row">
                <strong>{{ version.versionLabel }}</strong>
                <span v-if="version.isActive" class="sv-tag sv-tag--active">当前活跃</span>
                <span v-if="works[version.id]" class="sv-tag sv-tag--work">{{ works[version.id].label }}</span>
              </span>
              <span class="sv-option-meta">
                {{ dialogueSourceLabel(version.dialogueCountSource) }}
                <template v-if="version.scriptVersion"> · 脚本 {{ version.scriptVersion }}</template>
              </span>
            </span>

            <span class="sv-option-count" :class="{ 'is-missing': version.dialogueCount === null }">
              {{ countLabel(version.dialogueCount) }}
            </span>
          </label>
        </div>

        <div class="sv-dialog-footer">
          <button
            v-if="isEnabled"
            type="button"
            class="secondary-action danger"
            :disabled="saving"
            @click="emit('save', null)"
          >
            <Trash2 :size="14" aria-hidden="true" />关闭合计
          </button>
          <div class="sv-footer-right">
            <button
              type="button"
              class="secondary-action"
              :disabled="saving"
              @click="emit('update:open', false)"
            >
              取消
            </button>
            <button
              type="submit"
              class="primary-action"
              :disabled="saving || !draftIds.length"
            >
              <LoaderCircle v-if="saving" :size="14" class="animate-spin" aria-hidden="true" />
              保存代表包<template v-if="draftIds.length">（{{ draftIds.length }}）</template>
            </button>
          </div>
        </div>
      </form>
    </DialogContent>
  </Dialog>
</template>

<style scoped>
.sv-dialogue-dialog {
  max-width: 560px;
}

.sv-dialogue-summary {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 1px minmax(0, 1fr);
  align-items: center;
  gap: 14px;
  margin-top: 12px;
  padding: 12px 14px;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: 11px;
  background: color-mix(in srgb, var(--secondary) 68%, transparent);
}

.sv-summary-divider {
  height: 36px;
  background: color-mix(in srgb, var(--border) 85%, transparent);
}

.sv-summary-cell {
  display: grid;
  min-width: 0;
  gap: 4px;
}

.sv-summary-label {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--muted-foreground);
  font-size: 11.5px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sv-summary-value {
  color: var(--foreground);
  font-size: 20px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  line-height: 1.2;
}

.sv-summary-value--accent {
  color: var(--accent);
}

.sv-subtotal-badge {
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
  font-size: 10.5px;
  font-weight: 600;
}

.sv-work-groups {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 8px;
  margin: 10px 0 0;
  padding: 0;
  list-style: none;
}

.sv-work-chip {
  display: inline-flex;
  align-items: baseline;
  gap: 6px;
  padding: 4px 10px;
  border: 1px solid color-mix(in srgb, var(--accent) 30%, var(--border));
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent) 9%, var(--secondary));
  color: var(--foreground);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}

.sv-work-chip-name {
  color: var(--muted-foreground);
  font-weight: 500;
}

.sv-work-chip small {
  color: var(--warn);
  font-size: 11px;
}

.sv-missing-callout {
  display: flex;
  align-items: center;
  gap: 7px;
  margin: 10px 0 0;
  padding: 8px 11px;
  border: 1px solid color-mix(in srgb, var(--warn) 42%, var(--border));
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--warn) 10%, var(--card));
  color: var(--warn);
  font-size: 12px;
  line-height: 1.45;
}

.sv-missing-callout > svg {
  flex: none;
}

.sv-dialogue-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin-top: 14px;
}

.sv-list-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12px;
  font-weight: 500;
}

.sv-text-btn {
  padding: 2px 6px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--muted-foreground);
  font-size: 12px;
  transition: color var(--motion-fast) ease, background-color var(--motion-fast) ease;
}

.sv-text-btn:hover:not(:disabled) {
  background: var(--secondary);
  color: var(--foreground);
}

.sv-empty-list {
  margin: 0;
  padding: 24px 12px;
  border: 1px dashed var(--border);
  border-radius: var(--radius-control);
  color: var(--muted-foreground);
  font-size: 13px;
  text-align: center;
}

.sv-version-list {
  display: grid;
  gap: 7px;
  max-height: 42vh;
  padding-right: 2px;
  overflow: auto;
}

.sv-version-option {
  position: relative;
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 11px;
  padding: 10px 12px;
  border: 1px solid color-mix(in srgb, var(--border) 88%, transparent);
  border-radius: 10px;
  background: var(--background);
  cursor: pointer;
  transition: border-color var(--motion-fast) ease, background-color var(--motion-fast) ease, box-shadow var(--motion-fast) ease;
}

.sv-version-option:hover {
  border-color: color-mix(in srgb, var(--accent) 42%, var(--border));
  background: color-mix(in srgb, var(--accent) 4%, var(--background));
}

.sv-version-option.checked {
  border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  background: color-mix(in srgb, var(--accent) 9%, var(--card));
  box-shadow: var(--inner-highlight);
}

.sv-version-option.missing {
  border-style: dashed;
}

.sv-native-check {
  position: absolute;
  width: 1px;
  height: 1px;
  opacity: 0;
  pointer-events: none;
}

.sv-check-box {
  display: grid;
  width: 18px;
  height: 18px;
  place-items: center;
  border: 1.5px solid color-mix(in srgb, var(--muted-foreground) 55%, var(--border));
  border-radius: 5px;
  background: var(--card);
  color: var(--accent-foreground);
  transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease;
}

.sv-version-option.checked .sv-check-box {
  border-color: var(--accent);
  background: var(--accent);
}

.sv-native-check:focus-visible + .sv-check-box {
  outline: 2px solid var(--ring);
  outline-offset: 2px;
}

.sv-option-main {
  display: grid;
  min-width: 0;
  gap: 2px;
}

.sv-option-title-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.sv-option-title-row strong {
  color: var(--foreground);
  font-size: 13px;
  font-weight: 650;
  overflow-wrap: anywhere;
}

.sv-option-meta {
  color: var(--muted-foreground);
  font-size: 11.5px;
}

.sv-tag {
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  white-space: nowrap;
}

.sv-tag--active {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}

.sv-tag--work {
  border: 1px solid color-mix(in srgb, var(--border) 85%, transparent);
  background: var(--secondary);
  color: var(--foreground);
  font-weight: 500;
}

.sv-option-count {
  color: var(--foreground);
  font-size: 13px;
  font-weight: 650;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.sv-option-count.is-missing {
  color: var(--muted-foreground);
  font-size: 12px;
  font-weight: 500;
}

.sv-dialog-footer {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-top: 6px;
  padding-top: 12px;
  border-top: 1px solid color-mix(in srgb, var(--border) 75%, transparent);
}

.sv-footer-right {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-left: auto;
}
</style>
