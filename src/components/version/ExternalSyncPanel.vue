<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import {
  AlertTriangle,
  ArrowRightLeft,
  CheckCircle2,
  CloudUpload,
  Eye,
  Link2,
  Link2Off,
  LoaderCircle,
  Plug,
  RefreshCw,
  Search,
  Settings2,
} from "@lucide/vue";
import {
  externalConnectorApi,
  externalEnvironmentBadge,
  externalPushStatusLabel,
  type ExternalConnectorProfile,
  type ExternalNoteScope,
  type ExternalVersionPushPreview,
  type ExternalWorkMatchResult,
  type ProjectExternalSyncOverview,
  type VersionExternalSync,
} from "@/lib/external-connector-api";
import { toast } from "@/lib/toast";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  projectId: string;
  projectName: string;
  projectVersionId: string;
  versionLabel: string;
}>();

const router = useRouter();

const profiles = ref<ExternalConnectorProfile[]>([]);
const selectedProfileId = ref("");
const syncOverview = ref<ProjectExternalSyncOverview | null>(null);
const loading = ref(false);
const errorMessage = ref("");

// Match & bind
const matchMode = ref<"title" | "slug" | "workId">("title");
const matchQuery = ref("");
const matching = ref(false);
const matchResult = ref<ExternalWorkMatchResult | null>(null);
const matchResultContext = ref<{ projectId: string; profileId: string } | null>(null);
const bindingBusy = ref(false);

// Push options & preview
const noteScope = ref<ExternalNoteScope>("version");
const allowCreateDraftWork = ref(false);
const draftTitleCn = ref("");
const draftTitleOriginal = ref("");
const previewing = ref(false);
const pushing = ref(false);
const preview = ref<ExternalVersionPushPreview | null>(null);

let loadSeq = 0;
let matchSeq = 0;
let previewSeq = 0;

const enabledProfiles = computed(() =>
  profiles.value.filter((profile) => profile.enabled),
);

const selectedProfile = computed<ExternalConnectorProfile | null>(
  () =>
    enabledProfiles.value.find((profile) => profile.id === selectedProfileId.value) ??
    null,
);

const currentVersionSync = computed<VersionExternalSync | null>(() => {
  if (!syncOverview.value) return null;
  return (
    syncOverview.value.versions.find(
      (entry) => entry.projectVersionId === props.projectVersionId,
    ) ?? null
  );
});

const boundWork = computed(() => syncOverview.value?.boundWork ?? null);

const hasUncertainPending = computed(() => {
  const row = currentVersionSync.value;
  if (!row || !row.pendingSnapshotJson || row.svRevision < 1) return false;
  if (row.lastPushedRevision !== null && row.lastPushedRevision >= row.svRevision) return false;
  if (row.lastPushStatus !== "pending" && row.lastPushStatus !== "error") return false;
  return row.lastHttpStatus === null || row.lastHttpStatus >= 500 || row.lastHttpStatus === 200;
});

const canCreateFreshPush = computed(() => {
  if (!selectedProfile.value) return false;
  return Boolean(boundWork.value || allowCreateDraftWork.value);
});

const canBuildOrPush = computed(() => {
  if (!selectedProfile.value) return false;
  return Boolean(canCreateFreshPush.value || hasUncertainPending.value);
});

const formattedPreviewJson = computed(() =>
  preview.value ? JSON.stringify(preview.value.payload, null, 2) : "",
);

async function loadProfilesAndOverview() {
  const seq = ++loadSeq;
  if (!props.projectId) {
    profiles.value = [];
    syncOverview.value = null;
    return;
  }
  loading.value = true;
  errorMessage.value = "";
  try {
    const list = await externalConnectorApi.listProfiles();
    if (seq !== loadSeq) return;
    profiles.value = list;
    const enabled = list.filter((p) => p.enabled);
    if (!enabled.some((p) => p.id === selectedProfileId.value)) {
      selectedProfileId.value =
        enabled.find((p) => p.isDefault)?.id ?? enabled[0]?.id ?? "";
    }
    if (selectedProfileId.value) {
      const overview = await externalConnectorApi.getProjectSyncOverview(
        props.projectId,
        selectedProfileId.value,
      );
      if (seq !== loadSeq) return;
      syncOverview.value = overview;
    } else {
      syncOverview.value = null;
    }
  } catch (error) {
    if (seq === loadSeq) {
      errorMessage.value = describeError(error);
    }
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

async function reloadOverviewOnly() {
  if (!props.projectId || !selectedProfileId.value) {
    syncOverview.value = null;
    return;
  }
  const seq = ++loadSeq;
  loading.value = true;
  errorMessage.value = "";
  try {
    const overview = await externalConnectorApi.getProjectSyncOverview(
      props.projectId,
      selectedProfileId.value,
    );
    if (seq === loadSeq) {
      syncOverview.value = overview;
    }
  } catch (error) {
    if (seq === loadSeq) {
      errorMessage.value = describeError(error);
    }
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

async function runMatch() {
  if (!selectedProfileId.value || matching.value) return;
  const query = matchQuery.value.trim();
  if (!query) {
    toast.error("请输入作品标题、短名或作品 ID");
    return;
  }
  const seq = ++matchSeq;
  const reqProjectId = props.projectId;
  const reqProfileId = selectedProfileId.value;
  matching.value = true;
  errorMessage.value = "";
  matchResult.value = null;
  matchResultContext.value = null;
  try {
    const result = await externalConnectorApi.matchWork({
      profileId: reqProfileId,
      title: matchMode.value === "title" ? query : null,
      slug: matchMode.value === "slug" ? query : null,
      workId: matchMode.value === "workId" ? query : null,
    });
    if (
      seq !== matchSeq ||
      props.projectId !== reqProjectId ||
      selectedProfileId.value !== reqProfileId
    ) {
      return;
    }
    matchResult.value = result;
    matchResultContext.value = { projectId: reqProjectId, profileId: reqProfileId };
  } catch (error) {
    if (
      seq === matchSeq &&
      props.projectId === reqProjectId &&
      selectedProfileId.value === reqProfileId
    ) {
      errorMessage.value = describeError(error);
    }
  } finally {
    if (seq === matchSeq) matching.value = false;
  }
}

async function bindMatchedWork() {
  if (!selectedProfileId.value || !matchResult.value || bindingBusy.value) return;
  if (
    !matchResultContext.value ||
    matchResultContext.value.projectId !== props.projectId ||
    matchResultContext.value.profileId !== selectedProfileId.value
  ) {
    matchResult.value = null;
    matchResultContext.value = null;
    toast.error("当前连接器环境或项目已切换，请重新匹配远端作品后再绑定");
    return;
  }
  const reqProjectId = props.projectId;
  const reqProfileId = selectedProfileId.value;
  const matched = matchResult.value;
  bindingBusy.value = true;
  errorMessage.value = "";
  try {
    // Work-only binding: intentionally leave projectVersionId & externalVersionId null
    // so we never accidentally bind a local version to the remote work's currentVersionId.
    await externalConnectorApi.bindProjectWork({
      projectId: reqProjectId,
      profileId: reqProfileId,
      externalWorkId: matched.workId,
      externalWorkSlug: matched.workSlug,
      externalWorkTitle: matched.titleCn || matched.titleOriginal || null,
      editorialStatus: matched.editorialStatus,
      projectVersionId: null,
      externalVersionId: null,
    });
    matchResult.value = null;
    matchResultContext.value = null;
    preview.value = null;
    toast.success("已在该连接器环境绑定远端作品（未绑定特定版本）");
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
    `确定解除当前项目在「${selectedProfile.value.name}」下的远端作品绑定吗？\n\n仅清除该连接器环境的映射与待发快照，不影响本地版本数据或其他连接器环境。`,
  );
  if (!confirmed) return;
  bindingBusy.value = true;
  errorMessage.value = "";
  try {
    await externalConnectorApi.unbindProjectWork(props.projectId, selectedProfile.value.id);
    preview.value = null;
    matchResult.value = null;
    toast.success("已解除该连接器环境的远端作品绑定");
    await reloadOverviewOnly();
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    bindingBusy.value = false;
  }
}

async function buildPreview(forceNewRevision = false) {
  if (!selectedProfileId.value || previewing.value) return;
  const seq = ++previewSeq;
  const reqProjectId = props.projectId;
  const reqVersionId = props.projectVersionId;
  const reqProfileId = selectedProfileId.value;
  previewing.value = true;
  errorMessage.value = "";
  try {
    const result = await externalConnectorApi.previewVersionPush({
      projectId: reqProjectId,
      projectVersionId: reqVersionId,
      profileId: reqProfileId,
      noteScope: noteScope.value,
      allowCreateDraftWork: !boundWork.value && allowCreateDraftWork.value,
      draftTitleCn: draftTitleCn.value.trim() || props.projectName || null,
      draftTitleOriginal: draftTitleOriginal.value.trim() || null,
      forceNewRevision,
    });
    if (
      seq !== previewSeq ||
      props.projectId !== reqProjectId ||
      props.projectVersionId !== reqVersionId ||
      selectedProfileId.value !== reqProfileId
    ) {
      return;
    }
    preview.value = result;
  } catch (error) {
    if (
      seq === previewSeq &&
      props.projectId === reqProjectId &&
      props.projectVersionId === reqVersionId &&
      selectedProfileId.value === reqProfileId
    ) {
      errorMessage.value = describeError(error);
    }
  } finally {
    if (seq === previewSeq) previewing.value = false;
  }
}

async function pushNow(forceNewRevision = false) {
  if (!selectedProfile.value || pushing.value) return;
  if (!selectedProfile.value.hasSecret) {
    toast.error("该连接器尚未配置访问令牌，请先前往设置页填写");
    return;
  }
  const badge = externalEnvironmentBadge(selectedProfile.value.environmentLabel);
  if (badge.tone === "prod") {
    const confirmed = window.confirm(
      `确认向生产环境连接器「${selectedProfile.value.name}」推送版本「${props.versionLabel}」的脱敏游玩快照吗？`,
    );
    if (!confirmed) return;
  }
  pushing.value = true;
  errorMessage.value = "";
  try {
    const result = await externalConnectorApi.pushVersion({
      projectId: props.projectId,
      projectVersionId: props.projectVersionId,
      profileId: selectedProfile.value.id,
      noteScope: noteScope.value,
      allowCreateDraftWork: !boundWork.value && allowCreateDraftWork.value,
      draftTitleCn: draftTitleCn.value.trim() || props.projectName || null,
      draftTitleOriginal: draftTitleOriginal.value.trim() || null,
      forceNewRevision,
    });
    const statusText =
      result.status === "idempotent"
        ? `幂等一致（修订 #${result.svRevision}）`
        : result.createdDraftWork
          ? `已创建远端草稿作品并推送修订 #${result.svRevision}`
          : `推送成功（修订 #${result.svRevision}）`;
    toast.success(statusText);
    if (result.redirectedFromVersionId) {
      toast.info("检测到远端版本合并，已自动更新本地远端版本映射");
    }
    preview.value = null;
    await reloadOverviewOnly();
  } catch (error) {
    errorMessage.value = describeError(error);
    await reloadOverviewOnly();
  } finally {
    pushing.value = false;
  }
}

function openConnectorSettings() {
  void router.push({ path: "/settings", query: { tab: "connectors" } });
}

watch(
  () => [props.projectId, props.projectVersionId] as const,
  () => {
    matchSeq += 1;
    previewSeq += 1;
    matching.value = false;
    previewing.value = false;
    matchQuery.value = props.projectName;
    draftTitleCn.value = props.projectName;
    matchResult.value = null;
    matchResultContext.value = null;
    preview.value = null;
    void loadProfilesAndOverview();
  },
  { immediate: true },
);

watch(selectedProfileId, () => {
  matchSeq += 1;
  previewSeq += 1;
  matching.value = false;
  previewing.value = false;
  matchResult.value = null;
  matchResultContext.value = null;
  preview.value = null;
  void reloadOverviewOnly();
});

watch([noteScope, allowCreateDraftWork, draftTitleCn, draftTitleOriginal], () => {
  previewSeq += 1;
  previewing.value = false;
  preview.value = null;
});

onMounted(() => {
  matchQuery.value = props.projectName;
  draftTitleCn.value = props.projectName;
});
</script>

<template>
  <div class="sync-panel">
    <div v-if="loading && !profiles.length" class="sync-empty">
      <LoaderCircle :size="16" class="animate-spin" />正在读取本地连接器配置…
    </div>

    <div v-else-if="!enabledProfiles.length" class="sync-offline-box">
      <div class="sync-offline-copy">
        <Plug :size="18" />
        <div>
          <strong>当前处于纯本地离线模式</strong>
          <p>尚未启用任何外部连接器。如需将脱敏游玩指标与版本随记幂等推送至外部服务，可在设置页添加连接器档案。</p>
        </div>
      </div>
      <button type="button" class="secondary-action" @click="openConnectorSettings">
        <Settings2 :size="14" />配置外部连接器
      </button>
    </div>

    <template v-else>
      <div class="sync-profile-bar">
        <label class="sync-profile-picker">
          <span>目标环境</span>
          <select
            v-model="selectedProfileId"
            :disabled="loading || matching || previewing || bindingBusy || pushing"
          >
            <option v-for="prof in enabledProfiles" :key="prof.id" :value="prof.id">
              {{ prof.name }}（{{ prof.environmentLabel }}）
            </option>
          </select>
        </label>

        <span
          v-if="selectedProfile"
          class="env-pill"
          :data-tone="externalEnvironmentBadge(selectedProfile.environmentLabel).tone"
        >
          {{ externalEnvironmentBadge(selectedProfile.environmentLabel).text }}
        </span>
        <span v-if="selectedProfile" class="sync-base-url" :title="selectedProfile.baseUrl">
          {{ selectedProfile.baseUrl }}
        </span>

        <div class="sync-bar-actions">
          <button
            type="button"
            class="secondary-action"
            :disabled="loading"
            @click="loadProfilesAndOverview"
          >
            <RefreshCw :size="14" :class="{ 'animate-spin': loading }" />刷新
          </button>
          <button type="button" class="secondary-action" @click="openConnectorSettings">
            <Settings2 :size="14" />管理档案
          </button>
        </div>
      </div>

      <div v-if="errorMessage" class="sync-error" role="alert">
        <AlertTriangle :size="15" />
        <span>{{ errorMessage }}</span>
      </div>

      <!-- Work Binding Area -->
      <div class="sync-section">
        <div class="sync-section-head">
          <h4>1. 远端作品绑定（当前环境隔离）</h4>
          <button
            v-if="boundWork"
            type="button"
            class="secondary-action danger"
            :disabled="bindingBusy || pushing"
            @click="unbindWork"
          >
            <Link2Off :size="14" />解除绑定
          </button>
        </div>

        <div v-if="boundWork" class="bound-work-card">
          <div class="bound-work-main">
            <CheckCircle2 :size="16" class="ok-icon" />
            <div>
              <strong>{{ boundWork.externalWorkTitle || boundWork.externalWorkSlug || boundWork.externalWorkId }}</strong>
              <p>
                作品 ID：<code>{{ boundWork.externalWorkId }}</code>
                <template v-if="boundWork.externalWorkSlug">
                  · Slug：<code>{{ boundWork.externalWorkSlug }}</code>
                </template>
                <template v-if="boundWork.editorialStatus">
                  · 状态：{{ boundWork.editorialStatus }}
                </template>
              </p>
            </div>
          </div>
        </div>

        <div v-else class="unbound-work-box">
          <form class="match-form" @submit.prevent="runMatch">
            <select v-model="matchMode" :disabled="matching">
              <option value="title">按标题</option>
              <option value="slug">按 Slug</option>
              <option value="workId">按作品 ID</option>
            </select>
            <input
              v-model="matchQuery"
              type="text"
              placeholder="输入已有远端作品关键词…"
              :disabled="matching"
            />
            <button type="submit" class="secondary-action" :disabled="matching || !selectedProfile?.hasSecret">
              <LoaderCircle v-if="matching" :size="14" class="animate-spin" />
              <Search v-else :size="14" />
              匹配已有作品
            </button>
          </form>

          <div v-if="matchResult" class="match-result-card">
            <div>
              <strong>{{ matchResult.titleCn || matchResult.titleOriginal || matchResult.workSlug || matchResult.workId }}</strong>
              <p>
                作品 ID：<code>{{ matchResult.workId }}</code>
                <template v-if="matchResult.workSlug"> · Slug：<code>{{ matchResult.workSlug }}</code></template>
                <template v-if="matchResult.editorialStatus"> · {{ matchResult.editorialStatus }}</template>
              </p>
              <small>绑定时仅记录作品映射，不会把本地版本误绑到远端当前版本。</small>
            </div>
            <button
              type="button"
              class="primary-action"
              :disabled="bindingBusy"
              @click="bindMatchedWork"
            >
              <Link2 :size="14" />绑定此作品
            </button>
          </div>

          <label class="draft-toggle">
            <input v-model="allowCreateDraftWork" type="checkbox" :disabled="pushing" />
            <span>若远端尚未收录，允许首次推送时自动新建远端草稿作品（DRAFT）</span>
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
      </div>

      <!-- Version Sync Status & Outbound Preview / Push -->
      <div class="sync-section">
        <div class="sync-section-head">
          <h4>2. 版本「{{ versionLabel }}」脱敏预览与幂等推送</h4>
          <span
            class="sync-status-pill"
            :data-status="currentVersionSync?.lastPushStatus ?? 'idle'"
          >
            {{ externalPushStatusLabel(currentVersionSync?.lastPushStatus ?? null) }}
          </span>
        </div>

        <div v-if="currentVersionSync" class="sync-meta-grid">
          <span>本地修订号：<strong>#{{ currentVersionSync.svRevision }}</strong></span>
          <span>最近已推：<strong>{{ currentVersionSync.lastPushedRevision ? `#${currentVersionSync.lastPushedRevision}` : "—" }}</strong></span>
          <span>远端已采纳：<strong>{{ currentVersionSync.lastAdoptedRevision ? `#${currentVersionSync.lastAdoptedRevision}` : "未采纳" }}</strong></span>
          <span>远端版本 ID：<code>{{ currentVersionSync.externalVersionId || "未绑定（收件箱待定）" }}</code></span>
        </div>

        <div v-if="currentVersionSync?.lastRedirectedFromVersionId" class="sync-redirect-note">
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
            <select v-model="noteScope" :disabled="pushing || previewing">
              <option value="version">当前版本随记（默认）</option>
              <option value="project">项目总览随记（笔记/总览.md）</option>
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
              推送到「{{ selectedProfile?.name }}」
            </button>
            <button
              v-if="
                currentVersionSync?.lastPushStatus === 'conflict' ||
                currentVersionSync?.lastPushStatus === 'error' ||
                currentVersionSync?.lastPushStatus === 'pending' ||
                preview?.isReplay
              "
              type="button"
              class="secondary-action"
              :disabled="!canCreateFreshPush || !selectedProfile?.hasSecret || pushing"
              title="忽略未确认的冻结快照，递增 svRevision 按最新本地数据生成新修订并推送"
              @click="pushNow(true)"
            >
              强制新修订重推
            </button>
          </div>
        </div>

        <div v-if="preview" class="preview-box">
          <div class="preview-head">
            <span>
              出站快照预览 · <strong>svRevision #{{ preview.nextRevision }}</strong> ·
              {{ preview.isReplay ? "将原样幂等重放冻结快照" : "将生成新修订快照" }}
            </span>
            <span v-if="preview.willCreateDraftWork" class="preview-tag">含新建远端草稿</span>
          </div>

          <ul v-if="preview.sanitizationWarnings.length" class="preview-warnings">
            <li v-for="(warn, idx) in preview.sanitizationWarnings" :key="idx">
              <AlertTriangle :size="13" />{{ warn }}
            </li>
          </ul>

          <pre class="preview-json">{{ formattedPreviewJson }}</pre>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.sync-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.sync-empty {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
  color: var(--muted-foreground);
}

.sync-offline-box {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  flex-wrap: wrap;
  padding: 12px 14px;
  border-radius: var(--radius-control);
  border: 1px dashed var(--border);
  background: var(--background);
}

.sync-offline-copy {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  color: var(--muted-foreground);
}

.sync-offline-copy strong {
  color: var(--foreground);
  font-size: 13px;
}

.sync-offline-copy p {
  margin: 3px 0 0;
  font-size: 12px;
  line-height: 1.5;
}

.sync-profile-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 9px 12px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
}

.sync-profile-picker {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--muted-foreground);
}

.sync-profile-picker select,
.sync-note-scope select,
.match-form select {
  height: 30px;
  padding: 0 8px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--card);
  color: var(--foreground);
  font-size: 12px;
}

.env-pill {
  display: inline-flex;
  align-items: center;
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
  background: color-mix(in srgb, var(--primary) 16%, transparent);
  color: var(--primary);
}

.env-pill[data-tone="neutral"] {
  background: var(--muted);
  color: var(--muted-foreground);
}

.sync-base-url {
  font-family: "Cascadia Code", "JetBrains Mono", "Consolas", monospace;
  font-size: 11.5px;
  color: var(--muted-foreground);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 260px;
}

.sync-bar-actions {
  display: inline-flex;
  gap: 6px;
  margin-left: auto;
}

.sync-error {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 9px 11px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 12px;
  line-height: 1.45;
}

.sync-section {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px 14px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
}

.sync-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}

.sync-section-head h4 {
  margin: 0;
  font-size: 13px;
  color: var(--foreground);
}

.bound-work-card {
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--ok) 35%, var(--border));
  background: color-mix(in srgb, var(--ok) 6%, var(--card));
}

.bound-work-main {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}

.ok-icon {
  color: var(--ok);
  flex: none;
  margin-top: 2px;
}

.bound-work-main strong {
  font-size: 13px;
}

.bound-work-main p {
  margin: 3px 0 0;
  font-size: 12px;
  color: var(--muted-foreground);
}

.unbound-work-box {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.match-form {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.match-form input {
  flex: 1 1 200px;
  height: 30px;
  padding: 0 9px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--card);
  color: var(--foreground);
  font-size: 12.5px;
}

.match-result-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--primary) 40%, var(--border));
  background: color-mix(in srgb, var(--primary) 6%, var(--card));
}

.match-result-card p {
  margin: 3px 0;
  font-size: 12px;
  color: var(--muted-foreground);
}

.match-result-card small {
  font-size: 11.5px;
  color: var(--muted-foreground);
}

.draft-toggle {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 12.5px;
  color: var(--foreground);
  cursor: pointer;
}

.draft-fields {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

.draft-fields label {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  color: var(--muted-foreground);
}

.draft-fields input {
  height: 32px;
  padding: 0 9px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--card);
  color: var(--foreground);
  font-size: 12.5px;
}

.sync-status-pill {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  background: var(--muted);
  color: var(--muted-foreground);
}

.sync-status-pill[data-status="created"],
.sync-status-pill[data-status="updated"],
.sync-status-pill[data-status="idempotent"] {
  background: color-mix(in srgb, var(--ok) 16%, transparent);
  color: var(--ok);
}

.sync-status-pill[data-status="pending"] {
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
}

.sync-status-pill[data-status="conflict"],
.sync-status-pill[data-status="unauthorized"],
.sync-status-pill[data-status="error"] {
  background: color-mix(in srgb, var(--destructive) 16%, transparent);
  color: var(--destructive);
}

.sync-meta-grid {
  display: flex;
  align-items: center;
  gap: 14px;
  flex-wrap: wrap;
  font-size: 12px;
  color: var(--muted-foreground);
}

.sync-meta-grid strong,
.sync-meta-grid code {
  color: var(--foreground);
}

.sync-redirect-note {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 8px 10px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--ok) 35%, var(--border));
  background: color-mix(in srgb, var(--ok) 7%, var(--card));
  font-size: 12px;
}

.sync-last-error {
  font-size: 12px;
  color: var(--destructive);
}

.sync-controls {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}

.sync-note-scope {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--muted-foreground);
}

.sync-buttons {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.preview-box {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--card);
}

.preview-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12px;
  color: var(--muted-foreground);
}

.preview-head strong {
  color: var(--foreground);
}

.preview-tag {
  padding: 2px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--primary) 16%, transparent);
  color: var(--primary);
  font-size: 11px;
  font-weight: 600;
}

.preview-warnings {
  margin: 0;
  padding: 0;
  list-style: none;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.preview-warnings li {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--warn);
}

.preview-json {
  margin: 0;
  padding: 10px;
  max-height: 260px;
  overflow: auto;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--background);
  font-family: "Cascadia Code", "JetBrains Mono", "Consolas", monospace;
  font-size: 11.5px;
  line-height: 1.5;
  color: var(--foreground);
  user-select: text;
}

.secondary-action.danger:hover:not(:disabled) {
  border-color: var(--destructive);
  color: var(--destructive);
}

@media (max-width: 720px) {
  .draft-fields {
    grid-template-columns: 1fr;
  }
}
</style>
