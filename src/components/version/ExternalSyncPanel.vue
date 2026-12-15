<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import {
  AlertTriangle,
  ArrowRightLeft,
  CheckCircle2,
  CloudUpload,
  Eye,
  Link2,
  LoaderCircle,
  Lock,
  Plug,
  RefreshCw,
  Settings2,
} from "@lucide/vue";
import {
  externalConnectorApi,
  externalEnvironmentBadge,
  externalPushStatusLabel,
  externalVersionMustReplay,
  externalVersionPushBlockedByConflict,
  externalVersionTargetLocked,
  externalVersionWork,
  type ExternalConnectorProfile,
  type ExternalNoteScope,
  type ExternalVersionPushPreview,
  type ProjectExternalSyncOverview,
  type VersionExternalSync,
} from "@/lib/external-connector-api";
import { toast } from "@/lib/toast";
import { describeError } from "@/lib/vision-errors";
import ExternalVersionTargetDialog from "./ExternalVersionTargetDialog.vue";

const props = defineProps<{
  projectId: string;
  projectName: string;
  projectVersionId: string;
  versionLabel: string;
  preferredProfileId?: string;
}>();

const emit = defineEmits<{
  "sync-overview": [overview: ProjectExternalSyncOverview | null];
  "update:preferredProfileId": [profileId: string];
  "open-project-binding": [];
}>();

const router = useRouter();

const profiles = ref<ExternalConnectorProfile[]>([]);
const selectedProfileId = ref("");
const syncOverview = ref<ProjectExternalSyncOverview | null>(null);
const loading = ref(false);
const errorMessage = ref("");
const targetDialogOpen = ref(false);

const noteScope = ref<ExternalNoteScope>("version");
const allowCreateDraftWork = ref(false);
const draftTitleCn = ref("");
const draftTitleOriginal = ref("");
const preview = ref<ExternalVersionPushPreview | null>(null);
const previewing = ref(false);
const pushing = ref(false);

let loadSeq = 0;

const enabledProfiles = computed(() => profiles.value.filter((item) => item.enabled));
const selectedProfile = computed(
  () => enabledProfiles.value.find((item) => item.id === selectedProfileId.value) ?? null,
);
const currentVersionSync = computed<VersionExternalSync | null>(() => {
  if (!syncOverview.value) return null;
  return syncOverview.value.versions.find((row) => row.projectVersionId === props.projectVersionId) ?? null;
});
const boundWork = computed(() => syncOverview.value?.boundWork ?? null);
const effectiveWork = computed(() => externalVersionWork(currentVersionSync.value, boundWork.value));
const targetLocked = computed(() => externalVersionTargetLocked(currentVersionSync.value));
const mustReplay = computed(() => externalVersionMustReplay(currentVersionSync.value));
const pushBlockedByConflict = computed(() => externalVersionPushBlockedByConflict(currentVersionSync.value));

const lockMessage = computed(() => {
  if (pushBlockedByConflict.value || (!effectiveWork.value && !mustReplay.value)) return "历史目标待核实，已停止发送";
  if (mustReplay.value) return "目标已锁定，请原样重放待发快照以核实上次发送结果";
  return "首次发送后目标已锁定";
});

const canCreateDraft = computed(() => !effectiveWork.value && !targetLocked.value);
const canCreateFreshPush = computed(() => Boolean(
  selectedProfile.value && !loading.value && !pushBlockedByConflict.value && !mustReplay.value
    && (effectiveWork.value || (canCreateDraft.value && allowCreateDraftWork.value)),
));
const canBuildOrPush = computed(() => canCreateFreshPush.value || Boolean(
  selectedProfile.value && !loading.value && !pushBlockedByConflict.value && mustReplay.value,
));

const formattedPreviewJson = computed(() =>
  preview.value ? JSON.stringify(preview.value.payload, null, 2) : "",
);

const revisionSummary = computed(() => {
  const row = currentVersionSync.value;
  if (!row || (row.svRevision === 0 && !row.externalVersionId)) return "";
  const parts: string[] = [];
  if (row.svRevision > 0) parts.push(`修订 #${row.svRevision}`);
  if (row.lastPushedRevision !== null) parts.push(`已推 #${row.lastPushedRevision}`);
  if (row.lastAdoptedRevision !== null) parts.push(`已采纳 #${row.lastAdoptedRevision}`);
  if (row.externalVersionId) parts.push(`远端版本 ${row.externalVersionId}`);
  return parts.join(" · ");
});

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
      syncOverview.value = null;
      const stored = list.find((item) => item.isDefault) ?? list[0];
      if (stored) {
        const overview = await externalConnectorApi.getProjectSyncOverview(props.projectId, stored.id);
        if (seq === loadSeq) emit("sync-overview", overview);
      } else {
        emit("sync-overview", null);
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

async function buildPreview(forceNewRevision = false) {
  if (!selectedProfile.value || previewing.value) return;
  const reqProjectId = props.projectId;
  const reqVersionId = props.projectVersionId;
  const reqProfileId = selectedProfileId.value;
  previewing.value = true;
  preview.value = null;
  errorMessage.value = "";
  try {
    const result = await externalConnectorApi.previewVersionPush({
      projectId: reqProjectId,
      projectVersionId: reqVersionId,
      profileId: reqProfileId,
      noteScope: noteScope.value,
      allowCreateDraftWork: canCreateDraft.value && allowCreateDraftWork.value,
      draftTitleCn: draftTitleCn.value.trim() || props.projectName || null,
      draftTitleOriginal: draftTitleOriginal.value.trim() || null,
      forceNewRevision,
    });
    if (
      props.projectId !== reqProjectId
      || props.projectVersionId !== reqVersionId
      || selectedProfileId.value !== reqProfileId
    ) return;
    preview.value = result;
  } catch (error) {
    if (
      props.projectId === reqProjectId
      && props.projectVersionId === reqVersionId
      && selectedProfileId.value === reqProfileId
    ) {
      errorMessage.value = describeError(error);
    }
  } finally {
    previewing.value = false;
  }
}

async function pushNow(forceNewRevision = false) {
  if (!selectedProfile.value || pushing.value) return;
  if (!selectedProfile.value.hasSecret) {
    toast.error("当前连接器尚未保存访问令牌，请前往「设置 → 外部连接器」配置");
    return;
  }
  const badge = externalEnvironmentBadge(selectedProfile.value.environmentLabel);
  if (badge.tone === "prod") {
    const targetName = effectiveWork.value?.label || draftTitleCn.value.trim() || props.projectName || "远端作品";
    const confirmed = window.confirm(
      `确认向生产环境连接器「${selectedProfile.value.name}」推送版本「${props.versionLabel}」→「${targetName}」的脱敏游玩快照吗？`,
    );
    if (!confirmed) return;
  }
  if (forceNewRevision) {
    const ok = window.confirm(
      "确定强制生成新修订并重新推送吗？\n\n这会递增本地 svRevision，忽略上次未确认结果的冻结快照，并按当前最新数据生成新载荷。",
    );
    if (!ok) return;
  }
  pushing.value = true;
  errorMessage.value = "";
  const reqProjectId = props.projectId;
  const reqVersionId = props.projectVersionId;
  const reqProfileId = selectedProfile.value.id;
  try {
    const result = await externalConnectorApi.pushVersion({
      projectId: reqProjectId,
      projectVersionId: reqVersionId,
      profileId: reqProfileId,
      noteScope: noteScope.value,
      allowCreateDraftWork: canCreateDraft.value && allowCreateDraftWork.value,
      draftTitleCn: draftTitleCn.value.trim() || props.projectName || null,
      draftTitleOriginal: draftTitleOriginal.value.trim() || null,
      forceNewRevision,
      expectedContentFingerprint: forceNewRevision ? undefined : preview.value?.contentFingerprint,
    });
    const statusText =
      result.status === "idempotent"
        ? "远端已存在相同修订（幂等命中）"
        : result.createdDraftWork
          ? "已创建远端草稿作品并推送到收件箱"
          : "已推送到远端收件箱";
    toast.success(`${statusText}（svRevision #${result.svRevision}）`);
    preview.value = null;
    await reloadOverviewOnly();
  } catch (error) {
    await reloadOverviewOnly();
    if (
      props.projectId === reqProjectId
      && props.projectVersionId === reqVersionId
      && selectedProfileId.value === reqProfileId
    ) {
      preview.value = null;
      errorMessage.value = describeError(error);
    }
  } finally {
    pushing.value = false;
  }
}

async function onTargetSaved() {
  preview.value = null;
  toast.success("已保存版本推送目标");
  await reloadOverviewOnly();
}

function openConnectorSettings() {
  void router.push({ path: "/settings", query: { tab: "connectors" } });
}

watch(
  () => [props.projectId, props.projectVersionId],
  () => {
    draftTitleCn.value = props.projectName;
    draftTitleOriginal.value = "";
    allowCreateDraftWork.value = false;
    preview.value = null;
    syncOverview.value = null;
    targetDialogOpen.value = false;
    void loadProfilesAndOverview();
  },
  { immediate: true },
);

watch(
  () => props.projectName,
  (name) => {
    if (!draftTitleCn.value.trim()) draftTitleCn.value = name;
  },
);

watch(selectedProfileId, (nextId, prevId) => {
  if (!nextId || nextId === prevId) return;
  emit("update:preferredProfileId", nextId);
  preview.value = null;
  syncOverview.value = null;
  emit("sync-overview", null);
  targetDialogOpen.value = false;
  void reloadOverviewOnly();
});

watch([noteScope, allowCreateDraftWork, draftTitleCn, draftTitleOriginal], () => {
  preview.value = null;
});
</script>

<template>
  <div class="external-sync-panel">
    <div v-if="loading && !enabledProfiles.length" class="sync-state-row">
      <LoaderCircle :size="15" class="animate-spin" />
      <span>正在读取外部连接器档案…</span>
    </div>

    <div v-else-if="errorMessage && !enabledProfiles.length" class="sync-error" role="alert">
      <span>{{ errorMessage }}</span>
      <button type="button" class="secondary-action compact-action" @click="loadProfilesAndOverview">
        重新读取
      </button>
    </div>

    <div v-else-if="projectId && !enabledProfiles.length" class="sync-offline-box">
      <div class="sync-offline-copy">
        <Plug :size="17" aria-hidden="true" />
        <span>当前处于纯本地离线模式；可在设置页启用外部连接器后再按版本手动推送。</span>
      </div>
      <button type="button" class="secondary-action compact-action" @click="openConnectorSettings">
        <Settings2 :size="13" />配置连接器
      </button>
    </div>

    <template v-else>
      <div class="sync-top-bar">
        <div class="sync-env-group">
          <select
            v-if="enabledProfiles.length > 1"
            v-model="selectedProfileId"
            class="sync-env-select"
            aria-label="目标环境"
            :disabled="loading || previewing || pushing"
          >
            <option v-for="prof in enabledProfiles" :key="prof.id" :value="prof.id">
              {{ prof.name }}
            </option>
          </select>
          <strong v-else-if="selectedProfile" class="sync-env-name">{{ selectedProfile.name }}</strong>

          <span
            v-if="selectedProfile"
            class="env-pill"
            :data-tone="externalEnvironmentBadge(selectedProfile.environmentLabel).tone"
          >
            {{ externalEnvironmentBadge(selectedProfile.environmentLabel).text }}
          </span>
        </div>

        <div class="sync-top-right">
          <span
            class="sync-status-pill"
            :data-status="currentVersionSync?.lastPushStatus ?? 'idle'"
          >
            {{ externalPushStatusLabel(currentVersionSync?.lastPushStatus ?? null) }}
          </span>
          <button
            type="button"
            class="icon-action"
            title="刷新同步状态"
            aria-label="刷新同步状态"
            :disabled="loading"
            @click="loadProfilesAndOverview"
          >
            <RefreshCw :size="14" :class="{ 'animate-spin': loading }" />
          </button>
          <button
            type="button"
            class="icon-action"
            title="管理连接器档案"
            aria-label="管理连接器档案"
            @click="openConnectorSettings"
          >
            <Settings2 :size="14" />
          </button>
        </div>
      </div>

      <div v-if="errorMessage" class="sync-error" role="alert">
        <AlertTriangle :size="15" />
        <span>{{ errorMessage }}</span>
      </div>

      <div class="sync-target-row" :class="{ 'is-locked': targetLocked, 'is-unbound': !effectiveWork && !targetLocked }">
        <div class="sync-target-main">
          <template v-if="effectiveWork">
            <div class="sync-target-title">
              <Lock v-if="targetLocked" :size="14" class="target-icon warn" aria-hidden="true" />
              <CheckCircle2 v-else :size="15" class="target-icon ok" aria-hidden="true" />
              <strong>{{ effectiveWork.label }}</strong>
              <span class="source-chip" :class="{ accent: currentVersionSync?.usesVersionWork }">
                {{ currentVersionSync?.usesVersionWork ? "本版本单独指定" : "项目默认" }}
              </span>
              <span v-if="targetLocked" class="source-chip locked">已锁定</span>
            </div>
            <p class="sync-target-sub">
              <template v-if="targetLocked && mustReplay">{{ lockMessage }}</template>
              <template v-else-if="revisionSummary">{{ revisionSummary }}</template>
              <template v-else>
                远端版本：{{ currentVersionSync?.externalVersionId || "收件箱待确认" }}
              </template>
            </p>
          </template>

          <template v-else-if="targetLocked">
            <div class="sync-target-title">
              <Lock :size="14" class="target-icon warn" aria-hidden="true" />
              <strong>原目标待核实</strong>
              <span class="source-chip locked">已锁定</span>
            </div>
            <p class="sync-target-sub">{{ lockMessage }}</p>
          </template>

          <template v-else>
            <div class="sync-target-title">
              <Link2 :size="14" class="target-icon muted" aria-hidden="true" />
              <strong>尚未绑定远端作品</strong>
            </div>
            <p class="sync-target-sub">
              推荐在「项目总览」绑定项目默认作品，或为此版本单独指定目标 / 勾选下方新建草稿。
            </p>
          </template>
        </div>

        <div class="sync-target-actions">
          <button
            v-if="!boundWork && !targetLocked"
            type="button"
            class="secondary-action compact-action"
            :disabled="loading || pushing || previewing"
            @click="emit('open-project-binding')"
          >
            <Link2 :size="13" />绑定默认作品
          </button>
          <button
            type="button"
            class="secondary-action compact-action"
            aria-label="配置版本推送目标"
            title="配置版本推送目标"
            :disabled="loading || pushing || previewing"
            @click="targetDialogOpen = true"
          >
            {{ targetLocked ? "查看目标" : effectiveWork ? "更改目标" : "单独指定" }}
          </button>
        </div>
      </div>

      <div v-if="canCreateDraft" class="sync-draft-box">
        <label class="draft-toggle">
          <input v-model="allowCreateDraftWork" type="checkbox" :disabled="pushing" />
          <span>远端尚未收录时，首次推送自动新建远端草稿作品（DRAFT）</span>
        </label>
        <div v-if="allowCreateDraftWork" class="draft-fields">
          <label>
            <span>草稿标题（中文）</span>
            <input v-model="draftTitleCn" type="text" :disabled="pushing" />
          </label>
          <label>
            <span>原名（可选）</span>
            <input v-model="draftTitleOriginal" type="text" placeholder="留空则不发送" :disabled="pushing" />
          </label>
        </div>
      </div>

      <div v-if="currentVersionSync?.lastRedirectedFromVersionId && !pushBlockedByConflict" class="sync-redirect-note">
        <ArrowRightLeft :size="14" />
        <span>
          远端已合并旧版本 <code>{{ currentVersionSync.lastRedirectedFromVersionId }}</code>，本地已自动重定向至 <code>{{ currentVersionSync.externalVersionId }}</code>。
        </span>
      </div>

      <div v-if="currentVersionSync?.lastErrorMessage" class="sync-last-error">
        上次异常{{ currentVersionSync.lastHttpStatus ? `（HTTP ${currentVersionSync.lastHttpStatus}${currentVersionSync.lastErrorCode ? ` / ${currentVersionSync.lastErrorCode}` : ""}）` : "" }}：{{ currentVersionSync.lastErrorMessage }}
      </div>

      <div class="sync-controls">
        <label class="sync-note-scope">
          <span>附带随记</span>
          <select v-model="noteScope" :disabled="pushing || previewing || mustReplay">
            <option value="version">当前版本随记</option>
            <option value="project">项目总览随记</option>
            <option value="none">不附带随记</option>
          </select>
        </label>

        <div class="sync-buttons">
          <button
            type="button"
            class="secondary-action"
            :disabled="!canBuildOrPush || previewing || pushing"
            @click="buildPreview(false)"
          >
            <LoaderCircle v-if="previewing" :size="14" class="animate-spin" />
            <Eye v-else :size="14" />
            脱敏预览
          </button>
          <button
            type="button"
            class="primary-action"
            :disabled="!canBuildOrPush || !selectedProfile?.hasSecret || pushing"
            @click="pushNow(false)"
          >
            <LoaderCircle v-if="pushing" :size="14" class="animate-spin" />
            <CloudUpload v-else :size="14" />
            {{ mustReplay ? "原样重放待发快照" : `推送到「${selectedProfile?.name}」` }}
          </button>
          <button
            v-if="!mustReplay && !pushBlockedByConflict && (
              currentVersionSync?.lastPushStatus === 'conflict' ||
              currentVersionSync?.lastPushStatus === 'error' ||
              preview?.isReplay
            )"
            type="button"
            class="secondary-action"
            :disabled="!canCreateFreshPush || !selectedProfile?.hasSecret || pushing"
            title="按已锁定的目标生成并推送新的脱敏修订"
            @click="pushNow(true)"
          >
            强制新修订重推
          </button>
        </div>
      </div>

      <div v-if="preview" class="preview-box">
        <p class="sync-target-path" aria-label="推送目标路径">
          {{ preview.localVersionLabel }} → {{ preview.targetWorkTitle }}
          <template v-if="preview.payload.workId && preview.payload.workId !== preview.targetWorkTitle">（{{ preview.payload.workId }}）</template>
          → {{ preview.payload.versionId || "收件箱待确认版本" }}
          · {{ preview.usesVersionWork ? "版本单独指定" : targetLocked ? "沿用首次发送时的项目默认" : "沿用项目默认" }}
        </p>
        <div class="preview-head">
          <span>
            出站快照预览 · <strong>svRevision #{{ preview.nextRevision }}</strong> ·
            {{ preview.isReplay ? "原样重放待发快照" : "将生成新修订" }}
            <template v-if="preview.willCreateDraftWork"> · 将新建远端草稿作品</template>
          </span>
          <code>{{ preview.contentFingerprint.slice(0, 12) }}</code>
        </div>
        <ul v-if="preview.sanitizationWarnings.length" class="preview-warnings">
          <li v-for="(warn, idx) in preview.sanitizationWarnings" :key="idx">{{ warn }}</li>
        </ul>
        <pre class="preview-json">{{ formattedPreviewJson }}</pre>
      </div>

      <ExternalVersionTargetDialog
        v-if="selectedProfile && targetDialogOpen"
        v-model:open="targetDialogOpen"
        :project-id="projectId"
        :project-version-id="projectVersionId"
        :version-label="versionLabel"
        :profile="selectedProfile"
        :project-default="boundWork"
        :sync="currentVersionSync"
        :lock-message="lockMessage"
        @saved="onTargetSaved"
      />
    </template>
  </div>
</template>

<style scoped>
.external-sync-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.sync-state-row {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 13px;
}

.sync-offline-box {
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

.sync-offline-copy {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12.5px;
}

.sync-top-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
}

.sync-env-group,
.sync-top-right {
  display: flex;
  align-items: center;
  gap: 8px;
}

.sync-env-select {
  height: 30px;
  padding: 0 9px;
  border: 1px solid var(--input);
  border-radius: 8px;
  background: var(--background);
  color: var(--foreground);
  font-size: 12.5px;
  font-weight: 600;
}

.sync-env-name {
  color: var(--foreground);
  font-size: 13px;
  font-weight: 650;
}

.env-pill,
.sync-status-pill {
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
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

.sync-status-pill[data-status="created"],
.sync-status-pill[data-status="updated"],
.sync-status-pill[data-status="idempotent"] {
  background: color-mix(in srgb, var(--ok) 16%, transparent);
  color: var(--ok);
}

.sync-status-pill[data-status="pending"],
.sync-status-pill[data-status="conflict"] {
  background: color-mix(in srgb, var(--warn) 18%, transparent);
  color: var(--warn);
}

.sync-status-pill[data-status="error"] {
  background: color-mix(in srgb, var(--destructive) 16%, transparent);
  color: var(--destructive);
}

.sync-status-pill[data-status="idle"] {
  background: var(--secondary);
  color: var(--muted-foreground);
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
  transition: color var(--motion-fast) ease, border-color var(--motion-fast) ease;
}

.icon-action:hover:not(:disabled) {
  border-color: color-mix(in srgb, var(--accent) 42%, var(--border));
  color: var(--foreground);
}

.sync-error,
.sync-last-error {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 9px 12px;
  border: 1px solid color-mix(in srgb, var(--destructive) 42%, var(--border));
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 12.5px;
}

.sync-target-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px 14px;
  padding: 11px 13px;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: 10px;
  background: color-mix(in srgb, var(--secondary) 55%, var(--background));
}

.sync-target-row.is-unbound {
  border-style: dashed;
}

.sync-target-row.is-locked {
  border-color: color-mix(in srgb, var(--warn) 34%, var(--border));
}

.sync-target-main {
  display: grid;
  min-width: 0;
  gap: 3px;
}

.sync-target-title {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.sync-target-title strong {
  color: var(--foreground);
  font-size: 13.5px;
  font-weight: 650;
}

.target-icon {
  flex: none;
}

.target-icon.ok {
  color: var(--ok);
}

.target-icon.warn {
  color: var(--warn);
}

.target-icon.muted {
  color: var(--muted-foreground);
}

.source-chip {
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--secondary);
  color: var(--muted-foreground);
  font-size: 11px;
  font-weight: 550;
}

.source-chip.accent {
  background: color-mix(in srgb, var(--accent) 15%, transparent);
  color: var(--accent);
}

.source-chip.locked {
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
}

.sync-target-sub {
  margin: 0;
  color: var(--muted-foreground);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}

.sync-target-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.sync-draft-box {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border: 1px solid color-mix(in srgb, var(--border) 85%, transparent);
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--secondary) 45%, transparent);
}

.draft-toggle {
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--foreground);
  font-size: 12.5px;
  cursor: pointer;
}

.draft-fields {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}

.draft-fields label {
  display: flex;
  flex-direction: column;
  gap: 4px;
  color: var(--muted-foreground);
  font-size: 11.5px;
}

.draft-fields input {
  height: 32px;
  padding: 0 9px;
  border: 1px solid var(--input);
  border-radius: 8px;
  background: var(--card);
  color: var(--foreground);
  font-size: 12.5px;
}

.sync-redirect-note {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 8px 11px;
  border: 1px solid color-mix(in srgb, var(--info) 38%, var(--border));
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--info) 10%, var(--card));
  color: var(--foreground);
  font-size: 12px;
}

.sync-controls {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.sync-note-scope {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12.5px;
}

.sync-note-scope select {
  height: 34px;
  padding: 0 10px;
  border: 1px solid var(--input);
  border-radius: var(--radius-control);
  background: var(--background);
  color: var(--foreground);
  font-size: 12.5px;
}

.sync-buttons {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.preview-box {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: 10px;
  background: var(--background);
}

.sync-target-path {
  margin: 0;
  color: var(--foreground);
  font-size: 12.5px;
  font-weight: 550;
  overflow-wrap: anywhere;
}

.preview-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12px;
}

.preview-warnings {
  margin: 0;
  padding: 8px 12px 8px 24px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--warn) 12%, var(--card));
  color: var(--warn);
  font-size: 12px;
}

.preview-json {
  margin: 0;
  max-height: 240px;
  padding: 10px;
  overflow: auto;
  border-radius: 8px;
  background: var(--card);
  color: var(--foreground);
  font-size: 11.5px;
  line-height: 1.5;
}
</style>
