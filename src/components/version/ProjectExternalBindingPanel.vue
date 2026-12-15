<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import {
  AlertTriangle,
  CheckCircle2,
  Link2,
  Link2Off,
  LoaderCircle,
  Pencil,
  Plug,
  RefreshCw,
  Search,
  Settings2,
} from "@lucide/vue";
import {
  externalConnectorApi,
  externalEnvironmentBadge,
  type ExternalConnectorProfile,
  type ExternalWorkMatchResult,
  type ProjectExternalSyncOverview,
} from "@/lib/external-connector-api";
import { toast } from "@/lib/toast";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  projectId: string;
  projectName: string;
  preferredProfileId?: string;
}>();

const emit = defineEmits<{
  "sync-overview": [overview: ProjectExternalSyncOverview | null];
  "update:preferredProfileId": [profileId: string];
}>();

const router = useRouter();

const profiles = ref<ExternalConnectorProfile[]>([]);
const selectedProfileId = ref("");
const syncOverview = ref<ProjectExternalSyncOverview | null>(null);
const loading = ref(false);
const errorMessage = ref("");

const matchMode = ref<"title" | "slug" | "workId">("title");
const matchQuery = ref("");
const matching = ref(false);
const matchResult = ref<ExternalWorkMatchResult | null>(null);
const matchResultContext = ref<{ projectId: string; profileId: string } | null>(null);
const bindingBusy = ref(false);
const editingDefault = ref(false);

let loadSeq = 0;

const enabledProfiles = computed(() => profiles.value.filter((item) => item.enabled));
const selectedProfile = computed(
  () => enabledProfiles.value.find((item) => item.id === selectedProfileId.value) ?? null,
);
const boundWork = computed(() => syncOverview.value?.boundWork ?? null);
const lockedVersionCount = computed(
  () =>
    syncOverview.value?.versions.filter(
      (row) => row.lastPushedRevision !== null || row.lastAdoptedRevision !== null,
    ).length ?? 0,
);
const exceptionVersionCount = computed(
  () => syncOverview.value?.versions.filter((row) => row.usesVersionWork).length ?? 0,
);

function acceptOverview(overview: ProjectExternalSyncOverview | null) {
  syncOverview.value = overview;
  emit("sync-overview", overview);
}

async function loadProfilesAndOverview() {
  const seq = ++loadSeq;
  if (!props.projectId) {
    acceptOverview(null);
    return;
  }
  loading.value = true;
  errorMessage.value = "";
  try {
    const list = await externalConnectorApi.listProfiles();
    if (seq !== loadSeq) return;
    profiles.value = list;
    const enabled = list.filter((item) => item.enabled);
    const preferred = props.preferredProfileId
      ? enabled.find((item) => item.id === props.preferredProfileId)
      : undefined;
    const current = enabled.find((item) => item.id === selectedProfileId.value);
    const chosen = preferred ?? current ?? enabled.find((item) => item.isDefault) ?? enabled[0];
    selectedProfileId.value = chosen?.id ?? "";
    if (chosen) {
      emit("update:preferredProfileId", chosen.id);
      const overview = await externalConnectorApi.getProjectSyncOverview(props.projectId, chosen.id);
      if (seq !== loadSeq) return;
      acceptOverview(overview);
    } else {
      const stored = list.find((item) => item.isDefault) ?? list[0];
      if (stored) {
        const overview = await externalConnectorApi.getProjectSyncOverview(props.projectId, stored.id);
        if (seq === loadSeq) acceptOverview(overview);
      } else {
        acceptOverview(null);
      }
    }
  } catch (error) {
    if (seq === loadSeq) errorMessage.value = describeError(error);
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

async function reloadOverviewOnly() {
  const seq = ++loadSeq;
  if (!props.projectId || !selectedProfileId.value) {
    acceptOverview(null);
    return;
  }
  loading.value = true;
  errorMessage.value = "";
  try {
    const overview = await externalConnectorApi.getProjectSyncOverview(
      props.projectId,
      selectedProfileId.value,
    );
    if (seq === loadSeq) acceptOverview(overview);
  } catch (error) {
    if (seq === loadSeq) errorMessage.value = describeError(error);
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

async function runMatch() {
  if (!selectedProfile.value || matching.value) return;
  const query = matchQuery.value.trim();
  if (!query) {
    toast.error("请输入作品标题、Slug 或作品 ID");
    return;
  }
  const reqProjectId = props.projectId;
  const reqProfileId = selectedProfile.value.id;
  matching.value = true;
  errorMessage.value = "";
  matchResult.value = null;
  matchResultContext.value = null;
  try {
    const result = await externalConnectorApi.matchWork({
      profileId: reqProfileId,
      title: matchMode.value === "title" ? query : undefined,
      slug: matchMode.value === "slug" ? query : undefined,
      workId: matchMode.value === "workId" ? query : undefined,
    });
    if (props.projectId !== reqProjectId || selectedProfileId.value !== reqProfileId) return;
    matchResult.value = result;
    matchResultContext.value = { projectId: reqProjectId, profileId: reqProfileId };
  } catch (error) {
    if (props.projectId === reqProjectId && selectedProfileId.value === reqProfileId) {
      errorMessage.value = describeError(error);
    }
  } finally {
    matching.value = false;
  }
}

async function bindMatchedWork() {
  if (!selectedProfile.value || !matchResult.value || bindingBusy.value) return;
  if (
    !matchResultContext.value
    || matchResultContext.value.projectId !== props.projectId
    || matchResultContext.value.profileId !== selectedProfile.value.id
  ) {
    matchResult.value = null;
    matchResultContext.value = null;
    toast.error("项目或连接器环境已切换，请重新匹配远端作品");
    return;
  }
  bindingBusy.value = true;
  errorMessage.value = "";
  try {
    await externalConnectorApi.bindProjectWork({
      projectId: props.projectId,
      profileId: selectedProfile.value.id,
      externalWorkId: matchResult.value.workId,
      externalWorkSlug: matchResult.value.workSlug,
      externalWorkTitle: matchResult.value.titleCn || matchResult.value.titleOriginal,
      editorialStatus: matchResult.value.editorialStatus,
    });
    matchResult.value = null;
    matchResultContext.value = null;
    editingDefault.value = false;
    toast.success("已保存项目默认远端作品，新建版本将自动继承");
    await reloadOverviewOnly();
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    bindingBusy.value = false;
  }
}

async function unbindWork() {
  if (!selectedProfile.value || !boundWork.value || bindingBusy.value) return;
  const confirmed = window.confirm(
    `确定解除当前项目在「${selectedProfile.value.name}」下的默认作品绑定吗？\n\n仅影响尚未发送且沿用项目默认的版本，不影响已推送版本和单独指定作品的例外版本。`,
  );
  if (!confirmed) return;
  bindingBusy.value = true;
  errorMessage.value = "";
  try {
    await externalConnectorApi.unbindProjectWork(props.projectId, selectedProfile.value.id);
    editingDefault.value = false;
    toast.success("已解除项目默认作品绑定");
    await reloadOverviewOnly();
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    bindingBusy.value = false;
  }
}

function openConnectorSettings() {
  void router.push({ path: "/settings", query: { tab: "connectors" } });
}

watch(
  () => props.projectId,
  () => {
    matchQuery.value = props.projectName;
    matchResult.value = null;
    matchResultContext.value = null;
    editingDefault.value = false;
    syncOverview.value = null;
    void loadProfilesAndOverview();
  },
  { immediate: true },
);

watch(
  () => props.projectName,
  (name) => {
    if (!matchQuery.value.trim()) matchQuery.value = name;
  },
);

watch(selectedProfileId, (nextId, prevId) => {
  if (!nextId || nextId === prevId) return;
  emit("update:preferredProfileId", nextId);
  matchResult.value = null;
  matchResultContext.value = null;
  editingDefault.value = false;
  acceptOverview(null);
  void reloadOverviewOnly();
});
</script>

<template>
  <div class="project-binding-panel">
    <div v-if="loading && !enabledProfiles.length" class="panel-state">
      <LoaderCircle :size="15" class="animate-spin" />
      <span>正在读取外部连接器…</span>
    </div>

    <div v-else-if="errorMessage && !enabledProfiles.length" class="binding-error" role="alert">
      <span>{{ errorMessage }}</span>
      <button type="button" class="secondary-action compact-action" @click="loadProfilesAndOverview">
        重新读取
      </button>
    </div>

    <div v-else-if="projectId && !enabledProfiles.length" class="offline-strip">
      <div class="offline-copy">
        <Plug :size="16" aria-hidden="true" />
        <span>当前处于纯本地离线模式；如需同步游玩记录与随记，可在设置页启用外部连接器。</span>
      </div>
      <button type="button" class="secondary-action compact-action" @click="openConnectorSettings">
        <Settings2 :size="13" />配置连接器
      </button>
    </div>

    <template v-else>
      <div class="env-toolbar">
        <div class="env-identity">
          <select
            v-if="enabledProfiles.length > 1"
            v-model="selectedProfileId"
            class="env-select"
            aria-label="选择连接器环境"
            :disabled="loading || matching || bindingBusy"
          >
            <option v-for="prof in enabledProfiles" :key="prof.id" :value="prof.id">
              {{ prof.name }}
            </option>
          </select>
          <strong v-else-if="selectedProfile" class="env-name">{{ selectedProfile.name }}</strong>

          <span
            v-if="selectedProfile"
            class="env-pill"
            :data-tone="externalEnvironmentBadge(selectedProfile.environmentLabel).tone"
          >
            {{ externalEnvironmentBadge(selectedProfile.environmentLabel).text }}
          </span>
          <span v-if="selectedProfile" class="env-url" :title="selectedProfile.baseUrl">
            {{ selectedProfile.baseUrl }}
          </span>
        </div>

        <div class="env-actions">
          <button
            type="button"
            class="icon-action"
            title="刷新绑定状态"
            aria-label="刷新绑定状态"
            :disabled="loading"
            @click="loadProfilesAndOverview"
          >
            <RefreshCw :size="14" :class="{ 'animate-spin': loading }" />
          </button>
          <button
            type="button"
            class="icon-action"
            title="管理外部连接器档案"
            aria-label="管理外部连接器档案"
            @click="openConnectorSettings"
          >
            <Settings2 :size="14" />
          </button>
        </div>
      </div>

      <div v-if="errorMessage" class="binding-error" role="alert">
        <AlertTriangle :size="15" />
        <span>{{ errorMessage }}</span>
      </div>

      <div v-if="boundWork" class="bound-row">
        <div class="bound-info">
          <CheckCircle2 :size="17" class="ok-icon" aria-hidden="true" />
          <div class="bound-text">
            <div class="bound-title-line">
              <strong>{{ boundWork.externalWorkTitle || boundWork.externalWorkSlug || boundWork.externalWorkId }}</strong>
              <span class="meta-chip">项目默认</span>
              <span v-if="lockedVersionCount" class="meta-chip muted">已推 {{ lockedVersionCount }} 版</span>
              <span v-if="exceptionVersionCount" class="meta-chip accent">{{ exceptionVersionCount }} 版单独指定</span>
            </div>
            <p class="bound-sub">
              作品 ID：<code>{{ boundWork.externalWorkId }}</code>
              <template v-if="boundWork.externalWorkSlug"> · Slug：<code>{{ boundWork.externalWorkSlug }}</code></template>
              <template v-if="boundWork.editorialStatus"> · {{ boundWork.editorialStatus }}</template>
            </p>
          </div>
        </div>

        <div class="bound-actions">
          <button
            type="button"
            class="secondary-action compact-action"
            :disabled="loading || bindingBusy"
            :aria-expanded="editingDefault"
            @click="editingDefault = !editingDefault"
          >
            <Pencil :size="13" />{{ editingDefault ? "收起更换" : "更换作品" }}
          </button>
          <button
            type="button"
            class="secondary-action compact-action danger"
            :disabled="bindingBusy"
            @click="unbindWork"
          >
            <Link2Off :size="13" />解除绑定
          </button>
        </div>
      </div>

      <div v-if="!boundWork || editingDefault" class="match-box">
        <p v-if="!boundWork" class="match-hint">
          绑定项目默认作品后，本项目的各发行版本会自动沿用；遇到改名续作或独立重制条目时，可在对应版本里单独改目标。
        </p>
        <form class="match-form" @submit.prevent="runMatch">
          <select v-model="matchMode" :disabled="matching">
            <option value="title">按标题</option>
            <option value="slug">按 Slug</option>
            <option value="workId">按作品 ID</option>
          </select>
          <input
            v-model="matchQuery"
            type="text"
            placeholder="输入远端作品关键词…"
            :disabled="matching"
          />
          <button type="submit" class="secondary-action" :disabled="matching || !selectedProfile?.hasSecret">
            <LoaderCircle v-if="matching" :size="14" class="animate-spin" />
            <Search v-else :size="14" />
            匹配作品
          </button>
        </form>

        <div v-if="matchResult" class="match-result">
          <div class="match-result-copy">
            <strong>{{ matchResult.titleCn || matchResult.titleOriginal || matchResult.workSlug || matchResult.workId }}</strong>
            <p>
              作品 ID：<code>{{ matchResult.workId }}</code>
              <template v-if="matchResult.workSlug"> · Slug：<code>{{ matchResult.workSlug }}</code></template>
              <template v-if="matchResult.editorialStatus"> · {{ matchResult.editorialStatus }}</template>
            </p>
          </div>
          <button
            type="button"
            class="primary-action compact-action"
            :disabled="bindingBusy"
            @click="bindMatchedWork"
          >
            <Link2 :size="13" />绑定为默认作品
          </button>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.project-binding-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.panel-state {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 13px;
}

.offline-strip {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 12px;
  border: 1px dashed var(--border);
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--secondary) 55%, transparent);
}

.offline-copy {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12.5px;
}

.env-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
}

.env-identity {
  display: flex;
  min-width: 0;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.env-select {
  height: 30px;
  padding: 0 9px;
  border: 1px solid var(--input);
  border-radius: 8px;
  background: var(--background);
  color: var(--foreground);
  font-size: 12.5px;
  font-weight: 600;
}

.env-name {
  color: var(--foreground);
  font-size: 13px;
  font-weight: 650;
}

.env-pill {
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
}

.env-pill[data-tone="prod"] {
  background: color-mix(in srgb, var(--destructive) 16%, transparent);
  color: var(--destructive);
}

.env-pill[data-tone="test"] {
  background: color-mix(in srgb, var(--info) 16%, transparent);
  color: var(--info);
}

.env-pill[data-tone="neutral"] {
  background: var(--secondary);
  color: var(--muted-foreground);
}

.env-url {
  max-width: 280px;
  overflow: hidden;
  color: var(--muted-foreground);
  font-size: 12px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.env-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.icon-action {
  display: grid;
  width: 30px;
  height: 30px;
  place-items: center;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--secondary);
  color: var(--muted-foreground);
  transition: color var(--motion-fast) ease, border-color var(--motion-fast) ease, background-color var(--motion-fast) ease;
}

.icon-action:hover:not(:disabled) {
  border-color: color-mix(in srgb, var(--accent) 42%, var(--border));
  color: var(--foreground);
}

.binding-error {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 9px 12px;
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 12.5px;
}

.bound-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px 14px;
  padding: 12px 14px;
  border: 1px solid color-mix(in srgb, var(--ok) 32%, var(--border));
  border-radius: 10px;
  background: color-mix(in srgb, var(--ok) 7%, var(--background));
}

.bound-info {
  display: flex;
  min-width: 0;
  align-items: flex-start;
  gap: 10px;
}

.ok-icon {
  flex: none;
  margin-top: 2px;
  color: var(--ok);
}

.bound-text {
  min-width: 0;
}

.bound-title-line {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.bound-title-line strong {
  color: var(--foreground);
  font-size: 14px;
  font-weight: 650;
}

.meta-chip {
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--ok) 15%, transparent);
  color: var(--ok);
  font-size: 11px;
  font-weight: 600;
}

.meta-chip.muted {
  background: var(--secondary);
  color: var(--muted-foreground);
}

.meta-chip.accent {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--accent);
}

.bound-sub {
  margin: 4px 0 0;
  color: var(--muted-foreground);
  font-size: 12px;
}

.bound-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.match-box {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px 14px;
  border: 1px solid color-mix(in srgb, var(--border) 88%, transparent);
  border-radius: 10px;
  background: color-mix(in srgb, var(--secondary) 52%, transparent);
}

.match-hint {
  margin: 0;
  color: var(--muted-foreground);
  font-size: 12px;
  line-height: 1.5;
}

.match-form {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.match-form select,
.match-form input {
  height: 34px;
  padding: 0 10px;
  border: 1px solid var(--input);
  border-radius: var(--radius-control);
  background: var(--card);
  color: var(--foreground);
  font-size: 13px;
}

.match-form input {
  flex: 1;
  min-width: 180px;
}

.match-result {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 12px;
  border: 1px solid color-mix(in srgb, var(--accent) 34%, var(--border));
  border-radius: var(--radius-control);
  background: var(--card);
}

.match-result-copy strong {
  color: var(--foreground);
  font-size: 13.5px;
}

.match-result-copy p {
  margin: 3px 0 0;
  color: var(--muted-foreground);
  font-size: 12px;
}
</style>
