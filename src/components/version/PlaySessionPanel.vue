<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import {
  Clock,
  Coffee,
  LoaderCircle,
  PauseCircle,
  Pencil,
  Plus,
  StopCircle,
  Trash2,
} from "@lucide/vue";
import { useTauriEventListeners } from "@/composables/useTauriEventListeners";
import {
  formatPlayDuration,
  playSessionApi,
  playSessionModeLabel,
  playSessionStatusLabel,
  type PlaySession,
  type PlaySessionUpdatedEvent,
} from "@/lib/play-session-api";
import { toast } from "@/lib/toast";
import type { ProjectVersion } from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";

const props = withDefaults(
  defineProps<{
    projectId: string;
    projectVersionId?: string | null;
    unassignedOnly?: boolean;
    versions: ProjectVersion[];
    summaryTotals?: {
      count: number;
      rawSeconds: number;
      idleSeconds: number;
      effectiveSeconds: number;
    } | null;
  }>(),
  {
    projectVersionId: null,
    unassignedOnly: false,
    summaryTotals: null,
  },
);

const emit = defineEmits<{
  (event: "changed"): void;
}>();

const { listen, isActive } = useTauriEventListeners();

const scopeKey = computed(() => JSON.stringify([props.projectId, props.projectVersionId, props.unassignedOnly]));
const loadedScope = ref<string | null>(null);
const sessions = ref<PlaySession[]>([]);
const loading = ref(false);
const busy = ref(false);
const errorMessage = ref("");

// Manual entry form
const manualOpen = ref(false);
const manualHours = ref("1");
const manualMinutes = ref("0");
const manualIdleMinutes = ref("0");
const manualStartedAt = ref("");
const manualNote = ref("");
const manualVersionId = ref<string>("");

// Inline idle deduction editor
const editingSessionId = ref<string | null>(null);
const editIdleMinutes = ref("0");
const editNote = ref("");

const PAGE_SIZE = 5;
const page = ref(1);
let loadSeq = 0;

const totalRawSeconds = computed(() =>
  props.summaryTotals
    ? props.summaryTotals.rawSeconds
    : sessions.value.reduce((sum, item) => sum + item.rawDurationSeconds, 0),
);
const totalIdleSeconds = computed(() =>
  props.summaryTotals
    ? props.summaryTotals.idleSeconds
    : sessions.value.reduce((sum, item) => sum + item.idleDeductionSeconds, 0),
);
const totalEffectiveSeconds = computed(() =>
  props.summaryTotals
    ? props.summaryTotals.effectiveSeconds
    : sessions.value.reduce((sum, item) => sum + item.effectiveDurationSeconds, 0),
);
const totalSessionCount = computed(() =>
  props.summaryTotals ? props.summaryTotals.count : sessions.value.length,
);
const totalPages = computed(() => Math.max(1, Math.ceil(sessions.value.length / PAGE_SIZE)));
const pagedSessions = computed(() => {
  const safePage = Math.min(page.value, totalPages.value);
  const start = (safePage - 1) * PAGE_SIZE;
  return sessions.value.slice(start, start + PAGE_SIZE);
});
const runningSessions = computed(() =>
  sessions.value.filter((item) => item.status === "running"),
);

async function loadSessions(silent = false) {
  const seq = ++loadSeq;
  const scope = scopeKey.value;
  if (!props.projectId) {
    loading.value = false;
    sessions.value = [];
    return;
  }
  if (!silent) loading.value = true;
  errorMessage.value = "";
  try {
    const rows = await playSessionApi.listSessions({
      projectId: props.projectId,
      projectVersionId: props.unassignedOnly ? null : props.projectVersionId,
      unassignedOnly: props.unassignedOnly,
      limit: 200,
    });
    if (seq !== loadSeq || scope !== scopeKey.value || !isActive()) return;
    loadedScope.value = scope;
    sessions.value = rows;
    if (page.value > Math.max(1, Math.ceil(rows.length / PAGE_SIZE))) {
      page.value = Math.max(1, Math.ceil(rows.length / PAGE_SIZE));
    }
  } catch (error) {
    if (seq === loadSeq && isActive()) {
      errorMessage.value = describeError(error);
    }
  } finally {
    if (seq === loadSeq && isActive()) {
      loading.value = false;
    }
  }
}

function openManualForm() {
  manualHours.value = "1";
  manualMinutes.value = "0";
  manualIdleMinutes.value = "0";
  manualStartedAt.value = "";
  manualNote.value = "";
  manualVersionId.value = props.unassignedOnly ? "" : (props.projectVersionId ?? "");
  manualOpen.value = true;
}

function parseNonNegativeInt(raw: string): number | null {
  const trimmed = raw.trim();
  if (trimmed === "") return 0;
  if (!/^\d+$/.test(trimmed)) return null;
  return Number.parseInt(trimmed, 10);
}

async function submitManual() {
  if (!props.projectId || busy.value) return;
  const hours = parseNonNegativeInt(manualHours.value);
  const minutes = parseNonNegativeInt(manualMinutes.value);
  const idleMinutes = parseNonNegativeInt(manualIdleMinutes.value);
  if (hours === null || minutes === null || idleMinutes === null) {
    toast.error("时长与挂机扣减请输入非负整数");
    return;
  }
  const durationSeconds = hours * 3600 + minutes * 60;
  if (durationSeconds <= 0) {
    toast.error("补录总时长必须大于 0 分钟");
    return;
  }
  const idleSeconds = idleMinutes * 60;
  if (idleSeconds > durationSeconds) {
    toast.error("挂机扣减不能大于补录总时长");
    return;
  }
  const startedAt = manualStartedAt.value ? new Date(manualStartedAt.value) : null;
  if (startedAt && !Number.isFinite(startedAt.getTime())) {
    toast.error("请输入有效的开始时间");
    return;
  }

  busy.value = true;
  try {
    await playSessionApi.createManual({
      projectId: props.projectId,
      projectVersionId: manualVersionId.value || null,
      durationSeconds,
      idleDeductionSeconds: idleSeconds,
      startedAt: startedAt?.toISOString() ?? null,
      note: manualNote.value.trim() || null,
    });
    manualOpen.value = false;
    toast.success("已添加历史游玩记录");
    await loadSessions(true);
    emit("changed");
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

function canEditSession(session: PlaySession) {
  return loadedScope.value === scopeKey.value && sessions.value.includes(session);
}

function startEditIdle(session: PlaySession) {
  if (!canEditSession(session)) return;
  editingSessionId.value = session.id;
  editIdleMinutes.value = String(Math.round(session.idleDeductionSeconds / 60));
  editNote.value = session.note ?? "";
}

function cancelEditIdle() {
  editingSessionId.value = null;
}

async function saveEditIdle(session: PlaySession) {
  if (!canEditSession(session)) return;
  if (!props.projectId || busy.value) return;
  const minutes = parseNonNegativeInt(editIdleMinutes.value);
  if (minutes === null) {
    toast.error("挂机扣减分钟数必须为非负整数");
    return;
  }
  let idleSeconds = minutes * 60;
  if (idleSeconds > session.rawDurationSeconds) {
    // Allow capping cleanly when rounding minutes on a short session, or reject clearly.
    if (minutes === Math.ceil(session.rawDurationSeconds / 60) && session.rawDurationSeconds > 0) {
      idleSeconds = session.rawDurationSeconds;
    } else {
      toast.error(
        `挂机扣减不能超过原始时长（最多 ${Math.floor(session.rawDurationSeconds / 60)} 分钟）`,
      );
      return;
    }
  }

  busy.value = true;
  try {
    await playSessionApi.updateIdle({
      projectId: props.projectId,
      sessionId: session.id,
      idleDeductionSeconds: idleSeconds,
      note: editNote.value.trim() || null,
    });
    editingSessionId.value = null;
    toast.success("已更新挂机扣减与有效游玩时长");
    await loadSessions(true);
    emit("changed");
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function deductFullAsIdle(session: PlaySession) {
  if (!canEditSession(session)) return;
  if (!props.projectId || busy.value) return;
  busy.value = true;
  try {
    await playSessionApi.updateIdle({
      projectId: props.projectId,
      sessionId: session.id,
      idleDeductionSeconds: session.rawDurationSeconds,
      note: editNote.value.trim() || session.note || "全程挂机",
    });
    editingSessionId.value = null;
    toast.success("已将该次会话全部扣减为挂机");
    await loadSessions(true);
    emit("changed");
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function stopTracking(session: PlaySession) {
  if (!canEditSession(session)) return;
  if (!props.projectId || busy.value) return;
  busy.value = true;
  try {
    await playSessionApi.stopTracking(props.projectId, session.id);
    toast.success("已结束计时追踪（不会关闭正在运行的游戏）");
    await loadSessions(true);
    emit("changed");
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function reassignVersion(session: PlaySession, nextVersionId: string | null) {
  if (!canEditSession(session)) return;
  if (!props.projectId || busy.value) return;
  busy.value = true;
  try {
    await playSessionApi.assignVersion(props.projectId, session.id, nextVersionId);
    toast.success(nextVersionId ? "已更新游玩记录归属版本" : "已取消游玩记录版本归属");
    await loadSessions(true);
    emit("changed");
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

async function removeSession(session: PlaySession) {
  if (!canEditSession(session)) return;
  if (!props.projectId || busy.value) return;
  const confirmed = window.confirm(
    `确定删除这条 ${formatPlayDuration(session.effectiveDurationSeconds)} 的游玩记录吗？此操作无法撤销。`,
  );
  if (!confirmed) return;
  busy.value = true;
  try {
    await playSessionApi.deleteSession(props.projectId, session.id);
    toast.success("已删除游玩记录");
    await loadSessions(true);
    emit("changed");
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    busy.value = false;
  }
}

function formatStartedAt(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString([], {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

watch(
  scopeKey,
  () => {
    loadedScope.value = null;
    sessions.value = [];
    editingSessionId.value = null;
    manualOpen.value = false;
    page.value = 1;
    void loadSessions();
  },
  { immediate: true },
);

onMounted(async () => {
  try {
    await listen<PlaySessionUpdatedEvent>("play-sessions:updated", (event) => {
      if (!event.payload || event.payload.projectId !== props.projectId) return;
      void loadSessions(true);
      emit("changed");
    });
  } catch {
    // Browser preview without Tauri event bridge.
  }
});
</script>

<template>
  <div class="play-panel">
    <div class="play-summary-bar">
      <div class="play-stat">
        <span class="play-stat-label"><Clock :size="13" />有效游玩</span>
        <strong>{{ formatPlayDuration(totalEffectiveSeconds) }}</strong>
      </div>
      <div class="play-stat">
        <span class="play-stat-label"><Coffee :size="13" />挂机扣减</span>
        <strong>{{ formatPlayDuration(totalIdleSeconds) }}</strong>
      </div>
      <div class="play-stat">
        <span class="play-stat-label">原始总时长</span>
        <strong>{{ formatPlayDuration(totalRawSeconds) }}</strong>
      </div>
      <div class="play-stat">
        <span class="play-stat-label">记录条数</span>
        <strong>{{ totalSessionCount }} 次</strong>
      </div>

      <div class="play-bar-actions">
        <span v-if="runningSessions.length" class="running-badge">
          <span class="running-dot" />追踪中
        </span>
        <button
          type="button"
          class="secondary-action"
          :disabled="busy || !projectId"
          @click="manualOpen ? (manualOpen = false) : openManualForm()"
        >
          <Plus :size="14" />{{ manualOpen ? "收起补录" : "补录历史时长" }}
        </button>
      </div>
    </div>

    <form v-if="manualOpen" class="manual-form" @submit.prevent="submitManual">
      <div class="manual-grid">
        <label class="manual-field">
          <span>小时</span>
          <input v-model="manualHours" type="text" inputmode="numeric" :disabled="busy" />
        </label>
        <label class="manual-field">
          <span>分钟</span>
          <input v-model="manualMinutes" type="text" inputmode="numeric" :disabled="busy" />
        </label>
        <label class="manual-field">
          <span>其中挂机（分钟）</span>
          <input v-model="manualIdleMinutes" type="text" inputmode="numeric" :disabled="busy" />
        </label>
        <label class="manual-field">
          <span>归属版本</span>
          <select v-model="manualVersionId" :disabled="busy">
            <option value="">未归属版本</option>
            <option v-for="ver in versions" :key="ver.id" :value="ver.id">
              {{ ver.versionLabel }}
            </option>
          </select>
        </label>
      </div>
      <label class="manual-field manual-start-field">
        <span>开始时间（可选）</span>
        <input v-model="manualStartedAt" type="datetime-local" :disabled="busy" />
      </label>
      <div class="manual-note-row">
        <input
          v-model="manualNote"
          type="text"
          class="manual-note-input"
          placeholder="备注（可选，例如：补录此前已通关游玩时长）"
          :disabled="busy"
        />
        <button type="submit" class="primary-action" :disabled="busy">
          <LoaderCircle v-if="busy" :size="14" class="animate-spin" />
          保存补录
        </button>
      </div>
    </form>

    <div v-if="errorMessage" class="play-error" role="alert">{{ errorMessage }}</div>

    <div v-if="loading && !sessions.length" class="play-empty">
      <LoaderCircle :size="16" class="animate-spin" />正在加载游玩记录…
    </div>

    <div v-else-if="loadedScope === scopeKey && sessions.length" class="session-list">
      <div
        v-for="session in pagedSessions"
        :key="session.id"
        class="session-row"
        :class="{ running: session.status === 'running' }"
      >
        <div class="session-main">
          <div class="session-head">
            <strong>{{ formatPlayDuration(session.effectiveDurationSeconds) }}</strong>
            <span class="session-pill" :data-status="session.status">
              {{ playSessionStatusLabel(session.status) }}
            </span>
            <span class="session-pill muted">
              {{ playSessionModeLabel(session.trackingMode) }}
            </span>
            <span v-if="session.idleDeductionSeconds > 0" class="session-pill warn">
              {{
                !session.idleManuallyEdited && session.autoIdleSeconds > 0
                  ? `自动扣挂机 ${formatPlayDuration(session.idleDeductionSeconds)}`
                  : `已扣挂机 ${formatPlayDuration(session.idleDeductionSeconds)}`
              }}
            </span>
          </div>
          <div class="session-meta">
            <span>{{ session.startedAtKnown === false ? "日期未知" : formatStartedAt(session.startedAt) }}</span>
            <span v-if="session.executableName">· {{ session.executableName }}</span>
            <span v-if="session.idleDeductionSeconds > 0">
              · 原始 {{ formatPlayDuration(session.rawDurationSeconds) }}
            </span>
            <span v-if="session.idleManuallyEdited && session.autoIdleSeconds > 0">
              · 自动检测挂机 {{ formatPlayDuration(session.autoIdleSeconds) }}
            </span>
            <span v-if="session.note" class="session-note">· {{ session.note }}</span>
          </div>
        </div>

        <div class="session-actions">
          <button
            v-if="session.status === 'running'"
            type="button"
            class="secondary-action"
            :disabled="busy"
            title="仅结束本次计时追踪，不会关闭正在运行的游戏"
            @click="stopTracking(session)"
          >
            <StopCircle :size="14" />停止追踪
          </button>

          <button
            type="button"
            class="secondary-action"
            :disabled="busy"
            @click="editingSessionId === session.id ? cancelEditIdle() : startEditIdle(session)"
          >
            <Pencil :size="13" />挂机扣减
          </button>

          <select
            v-if="versions.length"
            class="session-version-select"
            :value="session.projectVersionId ?? ''"
            :disabled="busy"
            aria-label="修改游玩记录归属版本"
            @change="
              reassignVersion(
                session,
                ($event.target as HTMLSelectElement).value || null,
              )
            "
          >
            <option value="">未归属</option>
            <option v-for="ver in versions" :key="ver.id" :value="ver.id">
              {{ ver.versionLabel }}
            </option>
          </select>

          <button
            type="button"
            class="secondary-action danger icon-only"
            :disabled="busy || session.status === 'running'"
            :title="session.status === 'running' ? '请先停止追踪后再删除' : '删除此记录'"
            aria-label="删除游玩记录"
            @click="removeSession(session)"
          >
            <Trash2 :size="14" />
          </button>
        </div>

        <form
          v-if="editingSessionId === session.id"
          class="idle-editor"
          @submit.prevent="saveEditIdle(session)"
        >
          <label class="idle-field">
            <span>挂机扣减（分钟，最多 {{ Math.floor(session.rawDurationSeconds / 60) }}）</span>
            <input
              v-model="editIdleMinutes"
              type="text"
              inputmode="numeric"
              :disabled="busy"
            />
          </label>
          <label class="idle-field grow">
            <span>备注（可选）</span>
            <input
              v-model="editNote"
              type="text"
              placeholder="例如：中途切出去吃饭挂机 40 分钟"
              :disabled="busy"
            />
          </label>
          <div class="idle-editor-actions">
            <button
              type="button"
              class="secondary-action"
              :disabled="busy || session.rawDurationSeconds === 0"
              @click="deductFullAsIdle(session)"
            >
              <PauseCircle :size="13" />记为全程挂机
            </button>
            <button type="button" class="secondary-action" :disabled="busy" @click="cancelEditIdle">
              取消
            </button>
            <button type="submit" class="primary-action" :disabled="busy">
              保存扣减
            </button>
          </div>
        </form>
      </div>

      <div
        v-if="totalPages > 1 || totalSessionCount > sessions.length"
        class="session-pagination"
      >
        <span class="session-pagination-info">
          第 {{ page }} / {{ totalPages }} 页 · 显示最近 {{ sessions.length }} 条
          <template v-if="totalSessionCount > sessions.length">
            （数据库共 {{ totalSessionCount }} 次，上方总时长已全量统计）
          </template>
        </span>
        <div v-if="totalPages > 1" class="session-pagination-actions">
          <button
            type="button"
            class="secondary-action"
            :disabled="page <= 1"
            @click="page = Math.max(1, page - 1)"
          >
            上一页
          </button>
          <button
            type="button"
            class="secondary-action"
            :disabled="page >= totalPages"
            @click="page = Math.min(totalPages, page + 1)"
          >
            下一页
          </button>
        </div>
      </div>
    </div>

    <p v-else class="play-empty-text">
      暂无游玩记录。在「捕获」页通过 Scene Vault 启动游戏将自动追踪整棵进程树并记录时长，也可点击右上角手动补录历史时长。
    </p>
  </div>
</template>

<style scoped>
.play-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.play-summary-bar {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
}

.play-stat {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 92px;
}

.play-stat-label {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  color: var(--muted-foreground);
}

.play-stat strong {
  font-size: 14px;
  color: var(--foreground);
}

.play-bar-actions {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  margin-left: auto;
}

.running-badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 3px 9px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--ok) 16%, transparent);
  color: var(--ok);
  font-size: 11.5px;
  font-weight: 600;
}

.running-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--ok);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 25%, transparent);
}

.manual-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--primary) 35%, var(--border));
  background: color-mix(in srgb, var(--primary) 5%, var(--background));
}

.manual-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 10px;
}

.manual-field,
.idle-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  color: var(--muted-foreground);
}

.manual-field input,
.manual-field select,
.manual-note-input,
.idle-field input {
  height: 32px;
  padding: 0 9px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--card);
  color: var(--foreground);
  font-size: 12.5px;
}

.manual-note-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.manual-start-field { align-self: flex-start; max-width: 100%; }

.manual-note-input {
  flex: 1;
  min-width: 0;
}

.play-error {
  padding: 8px 10px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 12px;
}

.play-empty {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12.5px;
  color: var(--muted-foreground);
}

.play-empty-text {
  margin: 0;
  font-size: 12.5px;
  color: var(--muted-foreground);
  line-height: 1.5;
}

.session-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.session-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
}

.session-row.running {
  border-color: color-mix(in srgb, var(--ok) 48%, var(--border));
  background: color-mix(in srgb, var(--ok) 5%, var(--background));
}

.session-main {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  flex: 1 1 240px;
}

.session-head {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  font-size: 13.5px;
  color: var(--foreground);
}

.session-meta {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
  font-size: 12px;
  color: var(--muted-foreground);
}

.session-note {
  color: var(--foreground);
}

.session-pill {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  background: var(--muted);
  color: var(--muted-foreground);
}

.session-pill[data-status="running"] {
  background: color-mix(in srgb, var(--ok) 16%, transparent);
  color: var(--ok);
}

.session-pill[data-status="recovered"] {
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
}

.session-pill.warn {
  background: color-mix(in srgb, var(--warn) 14%, transparent);
  color: var(--warn);
}

.session-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.session-version-select {
  height: 30px;
  max-width: 140px;
  padding: 0 7px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--card);
  color: var(--foreground);
  font-size: 12px;
}

.secondary-action.icon-only {
  padding: 0 8px;
}

.secondary-action.danger:hover:not(:disabled) {
  border-color: var(--destructive);
  color: var(--destructive);
}

.idle-editor {
  display: flex;
  align-items: flex-end;
  gap: 10px;
  flex-wrap: wrap;
  width: 100%;
  padding-top: 10px;
  border-top: 1px dashed var(--border);
}

.idle-field.grow {
  flex: 1 1 200px;
}

.idle-editor-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
}

.session-pagination {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
  padding-top: 6px;
}

.session-pagination-info {
  font-size: 12px;
  color: var(--muted-foreground);
}

.session-pagination-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.session-pagination-actions .secondary-action {
  min-height: 28px;
  padding: 3px 10px;
  font-size: 12px;
}

@media (max-width: 720px) {
  .manual-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
