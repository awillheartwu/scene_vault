<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { Filter, RefreshCw } from "@lucide/vue";
import PaginationControls from "@/components/common/PaginationControls.vue";
import PlayActivityOverview from "@/components/history/PlayActivityOverview.vue";
import { useTauriEventListeners } from "@/composables/useTauriEventListeners";
import { captureApi, type Project } from "@/lib/capture-api";
import {
  formatPlayDuration,
  playSessionApi,
  playSessionStatusLabel,
  type PlayHistoryEntry,
  type PlaySessionUpdatedEvent,
} from "@/lib/play-session-api";
import { describeError } from "@/lib/vision-errors";

const projects = ref<Project[]>([]);
const projectId = ref("");
const entries = ref<PlayHistoryEntry[]>([]);
const page = ref(1);
const pageSize = ref(50);
const total = ref(0);
const loading = ref(true);
const error = ref("");
const activityRefresh = ref(0);
let loadRequest = 0;
const { listen } = useTauriEventListeners();

const sessionTime = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit",
  hourCycle: "h23",
});

function entryBadgeTone(entry: PlayHistoryEntry) {
  if (entry.source === "manual") return "manual";
  if (entry.status === "running") return "running";
  if (entry.status === "recovered") return "recovered";
  return "completed";
}

async function load() {
  const request = ++loadRequest;
  loading.value = true;
  error.value = "";
  try {
    const result = await playSessionApi.listHistory({
      projectId: projectId.value || null,
      limit: pageSize.value,
      offset: (page.value - 1) * pageSize.value,
    });
    if (request !== loadRequest) return;
    const lastPage = Math.max(1, Math.ceil(result.total / pageSize.value));
    if (page.value > lastPage) {
      page.value = lastPage;
      return;
    }
    entries.value = result.entries;
    total.value = result.total;
  } catch (cause) {
    if (request === loadRequest) error.value = describeError(cause);
  } finally {
    if (request === loadRequest) loading.value = false;
  }
}

function refresh() {
  activityRefresh.value++;
  void load();
}

watch([projectId, page, pageSize], () => void load());
onMounted(() => {
  void load();
  void captureApi.listProjects().then((result) => { projects.value = result; })
    .catch((cause) => console.warn("读取游玩历史的项目列表失败", cause));
  void listen<PlaySessionUpdatedEvent>("play-sessions:updated", ({ payload }) => {
    if (!projectId.value || payload.projectId === projectId.value) refresh();
  }).catch(() => undefined);
});
onBeforeUnmount(() => { loadRequest++; });
</script>

<template>
  <section class="play-history" aria-label="游玩记录">
    <header class="play-history-toolbar">
      <label class="project-filter">
        <Filter :size="14" aria-hidden="true" />
        <span>项目筛选</span>
        <select v-model="projectId" @change="page = 1">
          <option value="">全部项目</option>
          <option v-for="project in projects" :key="project.id" :value="project.id">{{ project.name }}</option>
        </select>
      </label>
      <button type="button" class="secondary-action toolbar-refresh" :disabled="loading" @click="refresh">
        <RefreshCw :size="14" :class="{ 'animate-spin': loading }" aria-hidden="true" />刷新
      </button>
    </header>

    <div class="play-history-body">
      <PlayActivityOverview :project-id="projectId" :refresh="activityRefresh" />

      <div class="play-history-section-head">
        <h3 class="play-history-details">全部明细</h3>
        <span v-if="total > 0" class="play-history-total">共 {{ total.toLocaleString() }} 条</span>
      </div>

      <div class="play-history-table" :aria-busy="loading">
        <p v-if="error" role="alert" class="play-history-message">{{ error }}</p>
        <p v-else-if="!entries.length" class="play-history-message">{{ loading ? "正在读取游玩记录…" : "暂无游玩记录" }}</p>
        <table v-else>
          <thead>
            <tr>
              <th>时间</th>
              <th>项目</th>
              <th>版本</th>
              <th class="col-duration">有效游玩</th>
              <th>记录类型</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="entry in entries" :key="entry.id">
              <td class="col-time">
                <time v-if="entry.startedAtKnown" :datetime="entry.startedAt">{{ sessionTime.format(new Date(entry.startedAt)) }}</time>
                <span v-else class="unknown-date">日期未知</span>
              </td>
              <td class="col-project">
                <RouterLink :to="{ path: '/versions', query: { projectId: entry.projectId } }">{{ entry.projectName }}</RouterLink>
              </td>
              <td class="col-version">
                <span :class="{ 'muted-cell': !entry.versionLabel }">{{ entry.versionLabel ?? "未归属版本" }}</span>
              </td>
              <td class="col-duration">
                <strong>{{ formatPlayDuration(entry.effectiveDurationSeconds) }}</strong>
              </td>
              <td class="col-type">
                <span class="entry-status-pill" :data-tone="entryBadgeTone(entry)">
                  {{ entry.source === "manual" ? "手动补录" : playSessionStatusLabel(entry.status) }}
                </span>
                <span v-if="entry.note" class="entry-note" :title="entry.note">{{ entry.note }}</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div v-if="total > 0" class="play-history-pagination">
        <PaginationControls
          v-model:page="page"
          :page-size="pageSize"
          :page-size-options="[20, 50, 100, 200]"
          :total="total"
          @update:page-size="(size) => { pageSize = size; page = 1; }"
        />
      </div>
    </div>
  </section>
</template>

<style scoped>
.play-history {
  display: flex;
  min-width: 0;
  min-height: 0;
  flex: 1;
  flex-direction: column;
  overflow: hidden;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: var(--radius-panel);
  background: var(--card);
  box-shadow: var(--card-shadow), var(--inner-highlight);
}

.play-history-toolbar {
  display: flex;
  flex: none;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  padding: 12px 18px;
  border-bottom: 1px solid var(--border);
  background: color-mix(in srgb, var(--secondary) 55%, transparent);
}

.project-filter {
  display: inline-flex;
  min-width: 0;
  align-items: center;
  gap: 8px;
  color: var(--muted-foreground);
  font-size: 12.5px;
  font-weight: 500;
}

.project-filter > svg {
  flex: none;
  color: var(--accent);
}

.project-filter select {
  width: 240px;
  min-width: 0;
  height: 34px;
  padding: 0 10px;
  border: 1px solid var(--input);
  border-radius: var(--radius-control);
  background: var(--card);
  color: var(--foreground);
  font-size: 13px;
  transition: border-color var(--motion-fast) ease;
}

.project-filter select:hover {
  border-color: color-mix(in srgb, var(--accent) 45%, var(--input));
}

.toolbar-refresh {
  flex: none;
  height: 34px;
  padding: 0 12px;
  font-size: 12.5px;
}

.play-history-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
}

.play-history-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 14px 18px 10px;
}

.play-history-details {
  margin: 0;
  color: var(--foreground);
  font-size: 13.5px;
  font-weight: 650;
}

.play-history-total {
  padding: 2px 9px;
  border-radius: 999px;
  background: var(--secondary);
  color: var(--muted-foreground);
  font-size: 11.5px;
  font-variant-numeric: tabular-nums;
}

.play-history-table {
  overflow-x: auto;
}

.play-history-message {
  padding: 28px 18px;
  margin: 0;
  color: var(--muted-foreground);
  font-size: 13px;
  text-align: center;
}

.play-history-message[role="alert"] {
  color: var(--destructive);
}

table {
  width: 100%;
  min-width: 600px;
  border-collapse: collapse;
  text-align: left;
  font-size: 13px;
}

th, td {
  padding: 10px 18px;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 72%, transparent);
}

thead th {
  border-top: 1px solid color-mix(in srgb, var(--border) 72%, transparent);
  background: color-mix(in srgb, var(--secondary) 65%, transparent);
  color: var(--muted-foreground);
  font-size: 11.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
}

tbody tr {
  transition: background-color var(--motion-fast) ease;
}

tbody tr:hover {
  background: color-mix(in srgb, var(--accent) 4.5%, transparent);
}

tbody tr:last-child td {
  border-bottom: none;
}

.col-time {
  width: 152px;
  white-space: nowrap;
}

.col-duration {
  width: 112px;
  text-align: right;
  white-space: nowrap;
}

td time, td strong {
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

td time, td .unknown-date, .muted-cell {
  color: var(--muted-foreground);
}

td .unknown-date {
  font-size: 12px;
}

td a {
  color: var(--foreground);
  font-weight: 600;
  text-decoration: none;
  overflow-wrap: anywhere;
  transition: color var(--motion-fast) ease;
}

td a:hover {
  color: var(--accent);
  text-decoration: underline;
  text-underline-offset: 3px;
}

.col-type {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 160px;
}

.entry-status-pill {
  flex: none;
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--secondary);
  color: var(--muted-foreground);
  font-size: 11.5px;
  font-weight: 550;
  white-space: nowrap;
}

.entry-status-pill[data-tone="completed"] {
  background: color-mix(in srgb, var(--ok) 13%, transparent);
  color: var(--ok);
}

.entry-status-pill[data-tone="running"] {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}

.entry-status-pill[data-tone="manual"] {
  background: color-mix(in srgb, var(--info) 13%, transparent);
  color: var(--info);
}

.entry-status-pill[data-tone="recovered"] {
  background: color-mix(in srgb, var(--warn) 14%, transparent);
  color: var(--warn);
}

.entry-note {
  min-width: 0;
  max-width: 240px;
  overflow: hidden;
  color: var(--muted-foreground);
  font-size: 12px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.play-history-pagination {
  padding: 10px 18px 14px;
  border-top: 1px solid color-mix(in srgb, var(--border) 72%, transparent);
}
</style>
