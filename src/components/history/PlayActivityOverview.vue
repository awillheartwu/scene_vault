<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { ChevronLeft, ChevronRight, Info, X } from "@lucide/vue";
import { adjacentPlayActivityDate, localDateKey, playActivityRange, type PlayPeriod } from "@/lib/play-activity-calendar";
import { formatPlayDuration, playSessionApi, playSessionStatusLabel, type PlayActivity, type PlayActivitySpan } from "@/lib/play-session-api";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{ projectId: string; refresh: number }>();

const periodOptions = [
  { value: "day", label: "日" },
  { value: "week", label: "周" },
  { value: "month", label: "月" },
  { value: "year", label: "年" },
] as const;
const period = ref<PlayPeriod>("day");
const showProjectBreakdown = computed(() => period.value === "week" || period.value === "month");
const anchor = ref(localDateKey(new Date()));
const range = computed(() => playActivityRange(anchor.value, period.value));
const activity = ref<PlayActivity | null>(null);
const selectedSpanId = ref<string | null>(null);
const loading = ref(true);
const error = ref("");
let requestId = 0;

const selectedSpan = computed(() =>
  activity.value?.timeline.find((span) => span.id === selectedSpanId.value) ?? null,
);
const totalSeconds = computed(() =>
  activity.value?.buckets.reduce((sum, bucket) => sum + bucket.effectiveSeconds, 0) ?? 0,
);
const peakBucketSeconds = computed(() =>
  Math.max(0, ...(activity.value?.buckets.map((bucket) => bucket.effectiveSeconds) ?? [])),
);
const maxBucketSeconds = computed(() => Math.max(1, peakBucketSeconds.value));
const usesEstimate = computed(() => activity.value?.buckets.some((bucket) => bucket.estimated) ?? false);

async function load(reset: boolean) {
  const request = ++requestId;
  if (reset) {
    activity.value = null;
    selectedSpanId.value = null;
  }
  loading.value = true;
  error.value = "";
  try {
    const result = await playSessionApi.getActivity({
      projectId: props.projectId || null,
      boundariesMs: range.value.boundariesMs,
      includeProjectBreakdown: showProjectBreakdown.value,
    });
    if (request === requestId) activity.value = result;
  } catch (cause) {
    if (request === requestId) error.value = describeError(cause);
  } finally {
    if (request === requestId) loading.value = false;
  }
}

watch([range, () => props.projectId], () => void load(true), { immediate: true });
watch(() => props.refresh, () => void load(false));
onBeforeUnmount(() => { requestId++; });

function selectDate(value: string, targetPeriod = period.value) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value) || value < "0001-01-01"
    || !Number.isFinite(new Date(`${value}T00:00:00`).getTime())) return;
  anchor.value = value;
  period.value = targetPeriod;
}

function onDateChange(event: Event) {
  const input = event.target as HTMLInputElement;
  selectDate(input.value);
  input.value = anchor.value;
}

const timeLabel = new Intl.DateTimeFormat("zh-CN", {
  month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit",
  hourCycle: "h23",
});
// Theme-aware chart tokens harmonized with both warm parchment (light) and slate teal (dark).
const projectColors = [
  "var(--chart-1)",
  "var(--chart-2)",
  "var(--info)",
  "var(--warn)",
  "var(--chart-4)",
  "var(--chart-3)",
];
const otherSeries = { id: null, name: "其他", color: "var(--muted-foreground)" };

const projectLegend = computed(() => {
  const data = activity.value;
  if (!showProjectBreakdown.value || !data) return [];
  const ids = new Set(data.buckets.flatMap((bucket) => bucket.segments?.map((segment) => segment.projectId) ?? []));
  const namedSeries = data.projects
    .filter((project) => ids.has(project.projectId))
    .map((project, index) => ({
      id: project.projectId,
      name: project.projectName,
      color: projectColors[index % projectColors.length],
    }));
  return ids.has(null) ? [...namedSeries, otherSeries] : namedSeries;
});

function projectSeries(projectId: string | null) {
  return projectLegend.value.find((series) => series.id === projectId) ?? otherSeries;
}

function projectColor(id: string) {
  let hash = 0;
  for (const char of id) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  return projectColors[hash % projectColors.length];
}

function axisPosition(atMs: number) {
  const { start, end } = range.value;
  return (atMs - start.getTime()) / (end.getTime() - start.getTime()) * 100;
}

const ticks = computed(() => [0, 6, 12, 18, 24].map((hour) => {
  const date = new Date(range.value.start);
  date.setHours(hour, 0, 0, 0);
  return { label: `${String(hour).padStart(2, "0")}:00`, left: `${axisPosition(date.getTime())}%` };
}));

const timelineRows = computed(() => {
  const groups = new Map<string, { name: string; lanes: { endMs: number; spans: PlayActivitySpan[] }[] }>();
  for (const span of activity.value?.timeline ?? []) {
    let group = groups.get(span.projectId);
    if (!group) {
      group = { name: span.projectName, lanes: [] };
      groups.set(span.projectId, group);
    }
    const lane = group.lanes.find((item) => item.endMs <= span.startMs);
    if (lane) {
      lane.endMs = span.endMs;
      lane.spans.push(span);
    } else {
      group.lanes.push({ endMs: span.endMs, spans: [span] });
    }
  }
  return groups;
});

function spanStyle(span: PlayActivitySpan) {
  const left = Math.max(0, axisPosition(span.startMs));
  const right = Math.min(100, axisPosition(span.endMs));
  return { left: `min(${left}%, calc(100% - 6px))`, width: `${Math.max(0, right - left)}%` };
}

function spanLabel(span: PlayActivitySpan) {
  return `${span.projectName} · ${span.versionLabel ?? "未归属版本"} · ${timeLabel.format(span.startMs)} – ${timeLabel.format(span.endMs)}`;
}

function bucketLabel(index: number) {
  const bucket = activity.value?.buckets[index];
  const total = `${range.value.buckets[index].label} · ${formatPlayDuration(bucket?.effectiveSeconds ?? 0)}${bucket?.estimated ? "（含跨日估算）" : ""}`;
  const breakdown = bucket?.segments?.map((segment) =>
    `${projectSeries(segment.projectId).name} · ${formatPlayDuration(segment.effectiveSeconds)}`,
  ) ?? [];
  return [total, ...breakdown].join("\n");
}
</script>

<template>
  <section class="play-activity" aria-label="游玩分析" :aria-busy="loading">
    <header class="activity-toolbar">
      <div class="period-switch" role="group" aria-label="统计粒度">
        <button v-for="option in periodOptions" :key="option.value" type="button"
          :aria-pressed="period === option.value" @click="period = option.value">{{ option.label }}</button>
      </div>
      <div class="date-navigation">
        <button type="button" class="nav-icon-btn" aria-label="上一段日期"
          @click="selectDate(adjacentPlayActivityDate(range.start, period, -1))">
          <ChevronLeft :size="15" aria-hidden="true" />
        </button>
        <input type="date" :value="anchor" aria-label="选择游玩日期" min="0001-01-01" max="9999-12-31" @change="onDateChange" />
        <button type="button" class="nav-icon-btn" aria-label="下一段日期"
          @click="selectDate(adjacentPlayActivityDate(range.start, period, 1))">
          <ChevronRight :size="15" aria-hidden="true" />
        </button>
        <button type="button" class="nav-today-btn" @click="selectDate(localDateKey(new Date()))">今天</button>
      </div>
    </header>

    <p v-if="error" class="analysis-message" role="alert">{{ error }}</p>
    <p v-else-if="!activity" class="analysis-message">正在读取游玩分析…</p>
    <template v-else>
      <div class="activity-summary">
        <strong class="range-label">{{ range.label }}</strong>
        <div class="summary-stats">
          <span class="summary-stat">有效游玩 <strong>{{ formatPlayDuration(totalSeconds) }}</strong></span>
          <span class="summary-stat">游玩会话 <strong>{{ activity.sessionCount }}</strong></span>
          <span class="summary-stat">作品 <strong>{{ activity.projects.length }}</strong></span>
        </div>
      </div>

      <div class="activity-charts" :class="{ 'activity-charts--timeline': period === 'day' }">
        <div class="activity-chart" :class="{ 'activity-chart--trend': period !== 'day' }">
          <div class="panel-head">
            <h3>{{ period === "day" ? "游玩时间轴" : "有效游玩趋势" }}</h3>
            <span v-if="period !== 'day' && peakBucketSeconds > 0" class="panel-meta">
              峰值 {{ formatPlayDuration(peakBucketSeconds) }}
            </span>
          </div>

          <template v-if="period === 'day'">
            <template v-if="timelineRows.size">
              <div class="timeline-axis" aria-hidden="true">
                <div class="timeline-ticks">
                  <span v-for="tick in ticks" :key="tick.label" :style="{ left: tick.left }">{{ tick.label }}</span>
                </div>
              </div>
              <div class="timeline-rows">
                <div v-for="[id, row] in timelineRows" :key="id" class="timeline-row" :style="{ '--game-color': projectColor(id) }">
                  <strong :title="row.name"><i class="series-dot" aria-hidden="true" /><span>{{ row.name }}</span></strong>
                  <div class="timeline-lanes">
                    <div v-for="lane in row.lanes" :key="lane.spans[0]?.id" class="timeline-track">
                      <i v-for="tick in ticks.slice(1, -1)" :key="tick.label" :style="{ left: tick.left }" aria-hidden="true" />
                      <button v-for="span in lane.spans" :key="span.id" type="button" class="timeline-span"
                        :style="spanStyle(span)" :title="spanLabel(span)" :aria-label="spanLabel(span)"
                        :aria-pressed="selectedSpanId === span.id" @click="selectedSpanId = span.id" />
                    </div>
                  </div>
                </div>
              </div>
              <p class="analysis-message">色块表示会话起止时间，点选任意色块查看有效时长。</p>
              <div v-if="selectedSpan" class="timeline-detail" :style="{ '--game-color': projectColor(selectedSpan.projectId) }">
                <span class="detail-title"><i class="series-dot" aria-hidden="true" /><strong>{{ selectedSpan.projectName }}</strong></span>
                <span class="detail-chip">{{ selectedSpan.versionLabel ?? "未归属版本" }}</span>
                <span class="detail-time">{{ timeLabel.format(selectedSpan.startMs) }} – {{ timeLabel.format(selectedSpan.endMs) }}</span>
                <span>当日有效 <strong>{{ formatPlayDuration(selectedSpan.effectiveSeconds) }}</strong>{{ selectedSpan.estimated ? "（分摊）" : "" }}</span>
                <span class="detail-chip">{{ playSessionStatusLabel(selectedSpan.status) }}</span>
                <button type="button" class="detail-close" aria-label="收起会话详情" @click="selectedSpanId = null">
                  <X :size="13" aria-hidden="true" />
                </button>
              </div>
            </template>
            <p v-else class="analysis-empty">当天没有带日期的游玩记录。</p>
          </template>

          <template v-else>
            <ul v-if="projectLegend.length" class="activity-legend" aria-label="游戏颜色">
              <li v-for="series in projectLegend" :key="series.id ?? 'other'" :title="series.name"
                :style="{ '--game-color': series.color }">
                <i aria-hidden="true" /><span>{{ series.name }}</span>
              </li>
            </ul>
            <div class="activity-bars-stage">
              <div class="bars-gridlines" aria-hidden="true">
                <span />
                <span />
              </div>
              <div class="activity-bars" :style="{ '--bucket-count': range.buckets.length }">
                <button v-for="(bucket, index) in range.buckets" :key="bucket.key" type="button"
                  :class="{ 'is-empty': activity.buckets[index].effectiveSeconds === 0 }"
                  :title="bucketLabel(index)" :aria-label="bucketLabel(index)"
                  @click="selectDate(bucket.key, period === 'year' ? 'month' : 'day')">
                  <span class="activity-bar-track">
                    <span
                      v-if="activity.buckets[index].effectiveSeconds > 0"
                      class="activity-bar"
                      :class="{ 'activity-bar--stacked': activity.buckets[index].segments?.length }"
                      :style="{ height: `${activity.buckets[index].effectiveSeconds / maxBucketSeconds * 100}%` }"
                    >
                      <span v-for="segment in activity.buckets[index].segments" :key="segment.projectId ?? 'other'"
                        class="activity-bar-segment" :style="{
                          height: `${segment.effectiveSeconds / activity.buckets[index].effectiveSeconds * 100}%`,
                          backgroundColor: projectSeries(segment.projectId).color,
                        }" />
                    </span>
                  </span>
                  <span class="activity-bar-label">{{ bucket.label }}</span>
                </button>
              </div>
            </div>
          </template>
          <p v-if="usesEstimate" class="analysis-message">跨午夜的会话按跨度分摊有效时长，分段数值为估算。</p>
        </div>

        <div class="activity-ranking">
          <div class="panel-head">
            <h3>游戏用时排行</h3>
            <span v-if="activity.projects.length" class="panel-meta">{{ activity.projects.length }} 部</span>
          </div>
          <ul v-if="activity.projects.length">
            <li v-for="(project, index) in activity.projects" :key="project.projectId"
              :style="{ '--game-color': showProjectBreakdown ? projectSeries(project.projectId).color : projectColor(project.projectId) }">
              <div class="rank-row-head">
                <span class="rank-index">{{ index + 1 }}</span>
                <i class="series-dot" aria-hidden="true" />
                <RouterLink :to="{ path: '/versions', query: { projectId: project.projectId } }" :title="project.projectName">
                  {{ project.projectName }}
                </RouterLink>
                <strong>{{ formatPlayDuration(project.effectiveSeconds) }}</strong>
              </div>
              <div class="rank-track" aria-hidden="true">
                <span :style="{ width: `${Math.max(2, project.effectiveSeconds / Math.max(1, totalSeconds) * 100)}%` }" />
              </div>
            </li>
          </ul>
          <p v-else class="analysis-empty">这个时段没有可排行的记录。</p>
        </div>
      </div>

      <p v-if="activity.unknownCount" class="unknown-summary">
        <Info :size="14" aria-hidden="true" />
        <span>
          日期未知的补录 <strong>{{ formatPlayDuration(activity.unknownSeconds) }}</strong> · {{ activity.unknownCount }} 条
          <small>计入项目总时长，单独汇总。</small>
        </span>
      </p>
    </template>
  </section>
</template>

<style scoped>
.play-activity {
  padding: 16px 18px 18px;
  border-bottom: 1px solid var(--border);
}

.activity-toolbar,
.activity-summary,
.summary-stats,
.date-navigation {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.activity-toolbar {
  justify-content: space-between;
  margin-bottom: 14px;
}

.period-switch {
  display: inline-flex;
  gap: 2px;
  padding: 3px;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: var(--radius-control);
  background: var(--secondary);
}

.period-switch button {
  min-width: 38px;
  height: 28px;
  padding: 0 10px;
  border: 1px solid transparent;
  border-radius: 6px;
  background: transparent;
  color: var(--muted-foreground);
  font-size: 12.5px;
  font-weight: 500;
  transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease, border-color var(--motion-fast) ease, box-shadow var(--motion-fast) ease;
}

.period-switch button:hover {
  color: var(--foreground);
}

.period-switch button[aria-pressed="true"] {
  border-color: color-mix(in srgb, var(--accent) 26%, var(--border));
  background: var(--card);
  color: var(--accent);
  font-weight: 650;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
}

.date-navigation input {
  height: 32px;
  padding: 0 10px;
  border: 1px solid var(--input);
  border-radius: var(--radius-control);
  background: var(--background);
  color: var(--foreground);
  font-size: 12.5px;
  font-variant-numeric: tabular-nums;
}

.nav-icon-btn,
.nav-today-btn {
  display: inline-flex;
  height: 32px;
  align-items: center;
  justify-content: center;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  background: var(--secondary);
  color: var(--foreground);
  font-size: 12.5px;
  font-weight: 500;
  transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease, color var(--motion-fast) ease;
}

.nav-icon-btn {
  width: 32px;
  padding: 0;
}

.nav-today-btn {
  padding: 0 12px;
}

.nav-icon-btn:hover,
.nav-today-btn:hover {
  border-color: color-mix(in srgb, var(--accent) 42%, var(--border));
  background: color-mix(in srgb, var(--accent) 10%, var(--secondary));
  color: var(--accent);
}

.activity-summary {
  justify-content: space-between;
  gap: 8px 16px;
  margin-bottom: 14px;
}

.range-label {
  color: var(--foreground);
  font-size: 15px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  letter-spacing: -0.01em;
}

.summary-stats {
  gap: 8px;
}

.summary-stat {
  display: inline-flex;
  align-items: baseline;
  gap: 6px;
  padding: 4px 11px;
  border: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
  border-radius: 999px;
  background: color-mix(in srgb, var(--secondary) 72%, transparent);
  color: var(--muted-foreground);
  font-size: 12px;
}

.summary-stat strong {
  color: var(--foreground);
  font-weight: 650;
  font-variant-numeric: tabular-nums;
}

.activity-charts {
  display: grid;
  grid-template-columns: minmax(0, 2.2fr) minmax(220px, 1fr);
  gap: 14px;
}

.activity-charts--timeline {
  align-items: start;
}

.activity-chart,
.activity-ranking {
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
  border-radius: 11px;
  background: color-mix(in srgb, var(--secondary) 48%, var(--background));
}

.activity-chart--trend {
  display: flex;
  flex-direction: column;
}

.panel-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 10px;
  margin-bottom: 12px;
}

h3 {
  margin: 0;
  color: var(--foreground);
  font-size: 13px;
  font-weight: 650;
}

.panel-meta {
  color: var(--muted-foreground);
  font-size: 11.5px;
  font-variant-numeric: tabular-nums;
}

.analysis-message {
  margin: 10px 0 0;
  color: var(--muted-foreground);
  font-size: 11.5px;
}

.analysis-message[role="alert"] {
  color: var(--destructive);
}

.analysis-empty {
  padding: 28px 12px;
  margin: 0;
  color: var(--muted-foreground);
  font-size: 12.5px;
  text-align: center;
}

.series-dot {
  width: 7px;
  height: 7px;
  flex: none;
  border-radius: 50%;
  background: var(--game-color);
}

.activity-legend {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 14px;
  margin: 0 0 12px;
  padding: 0;
  color: var(--muted-foreground);
  font-size: 11.5px;
  list-style: none;
}

.activity-legend li {
  display: inline-flex;
  max-width: 150px;
  min-width: 0;
  align-items: center;
  gap: 5px;
}

.activity-legend i {
  width: 8px;
  height: 8px;
  flex: none;
  border-radius: 50%;
  background: var(--game-color);
}

.activity-legend li > span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.activity-bars-stage {
  position: relative;
  display: flex;
  flex: 1 0 auto;
  flex-direction: column;
}

.bars-gridlines {
  position: absolute;
  inset: 0 0 22px;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  pointer-events: none;
}

.bars-gridlines span {
  border-top: 1px dashed color-mix(in srgb, var(--border) 62%, transparent);
}

.activity-bars {
  position: relative;
  z-index: 1;
  display: grid;
  flex: 1 0 auto;
  grid-template-columns: repeat(var(--bucket-count), minmax(0, 1fr));
  gap: 3px;
}

.activity-bars button {
  display: grid;
  min-width: 0;
  grid-template-rows: minmax(168px, 1fr) auto;
  gap: 6px;
  padding: 2px 1px 0;
  border: none;
  border-radius: 6px;
  background: transparent;
  transition: background-color var(--motion-fast) ease;
}

.activity-bars button:hover,
.activity-bars button:focus-visible {
  background: color-mix(in srgb, var(--accent) 10%, transparent);
}

.activity-bars button.is-empty .activity-bar-label {
  opacity: 0.65;
}

.activity-bar-track {
  display: flex;
  align-items: flex-end;
  justify-content: center;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
}

.activity-bar {
  display: flex;
  width: min(74%, 26px);
  min-height: 4px;
  flex-direction: column-reverse;
  overflow: hidden;
  border-radius: 4px 4px 0 0;
  background: var(--chart-1);
  transition: height var(--motion-base) ease, filter var(--motion-fast) ease;
}

.activity-bars button:hover .activity-bar {
  filter: brightness(1.08);
}

.activity-bar--stacked {
  background: transparent;
  gap: 1px;
}

.activity-bar-segment {
  flex: none;
  min-height: 2px;
}

.activity-bar-label {
  overflow: hidden;
  color: var(--muted-foreground);
  font-size: 10.5px;
  font-variant-numeric: tabular-nums;
  text-align: center;
  white-space: nowrap;
}

.timeline-axis,
.timeline-row {
  display: grid;
  grid-template-columns: minmax(90px, 24%) minmax(0, 1fr);
  align-items: center;
  gap: 12px;
}

.timeline-axis {
  margin-bottom: 6px;
}

.timeline-ticks {
  position: relative;
  grid-column: 2;
  height: 18px;
  color: var(--muted-foreground);
  font-size: 10.5px;
  font-variant-numeric: tabular-nums;
}

.timeline-ticks span {
  position: absolute;
  transform: translateX(-50%);
  white-space: nowrap;
}

.timeline-ticks span:first-child {
  transform: none;
}

.timeline-ticks span:last-child {
  transform: translateX(-100%);
}

.timeline-rows {
  display: grid;
  gap: 8px;
}

.timeline-row > strong {
  display: flex;
  min-width: 0;
  align-items: center;
  gap: 7px;
  color: var(--foreground);
  font-size: 12px;
  font-weight: 550;
}

.timeline-row > strong > span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.timeline-lanes {
  display: grid;
  min-width: 0;
  gap: 4px;
}

.timeline-track {
  position: relative;
  height: 24px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--secondary) 92%, var(--border));
}

.timeline-track i {
  position: absolute;
  top: 0;
  bottom: 0;
  border-left: 1px dashed color-mix(in srgb, var(--border) 85%, transparent);
  pointer-events: none;
}

.timeline-span {
  position: absolute;
  top: 3px;
  bottom: 3px;
  min-width: 6px;
  border: none;
  border-radius: 4px;
  background: var(--game-color);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.16);
  transition: filter var(--motion-fast) ease, transform var(--motion-fast) ease;
}

.timeline-span:hover {
  filter: brightness(1.1);
}

.timeline-span[aria-pressed="true"],
.timeline-span:focus-visible {
  z-index: 2;
  outline: 2px solid var(--foreground);
  outline-offset: 1px;
}

.timeline-detail {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 12px;
  margin-top: 10px;
  padding: 9px 12px;
  border: 1px solid color-mix(in srgb, var(--border) 90%, transparent);
  border-radius: var(--radius-control);
  background: var(--card);
  color: var(--muted-foreground);
  font-size: 12px;
}

.detail-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--foreground);
}

.timeline-detail strong {
  color: var(--foreground);
  font-variant-numeric: tabular-nums;
}

.detail-time {
  font-variant-numeric: tabular-nums;
}

.detail-chip {
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--secondary);
  color: var(--foreground);
  font-size: 11px;
}

.detail-close {
  display: grid;
  width: 22px;
  height: 22px;
  margin-left: auto;
  place-items: center;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--muted-foreground);
}

.detail-close:hover {
  background: var(--secondary);
  color: var(--foreground);
}

.activity-ranking ul {
  display: grid;
  gap: 10px;
  max-height: 280px;
  margin: 0;
  padding: 0 2px 0 0;
  overflow: auto;
  list-style: none;
}

.activity-ranking li {
  display: grid;
  gap: 5px;
  padding: 4px 6px;
  border-radius: 7px;
  transition: background-color var(--motion-fast) ease;
}

.activity-ranking li:hover {
  background: color-mix(in srgb, var(--accent) 5%, transparent);
}

.rank-row-head {
  display: grid;
  grid-template-columns: 16px auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 7px;
  font-size: 12.5px;
}

.rank-index {
  color: var(--muted-foreground);
  font-size: 11px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  text-align: right;
}

.activity-ranking a {
  overflow: hidden;
  color: var(--foreground);
  font-weight: 550;
  text-decoration: none;
  text-overflow: ellipsis;
  white-space: nowrap;
  transition: color var(--motion-fast) ease;
}

.activity-ranking a:hover {
  color: var(--accent);
}

.activity-ranking strong {
  color: var(--foreground);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.rank-track {
  height: 6px;
  overflow: hidden;
  border-radius: 999px;
  background: color-mix(in srgb, var(--secondary) 92%, var(--border));
}

.rank-track span {
  display: block;
  height: 100%;
  border-radius: inherit;
  background: var(--game-color);
  transition: width var(--motion-base) ease;
}

.unknown-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 14px 0 0;
  padding: 9px 12px;
  border: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
  border-radius: var(--radius-control);
  background: color-mix(in srgb, var(--secondary) 65%, transparent);
  color: var(--muted-foreground);
  font-size: 12px;
}

.unknown-summary > svg {
  flex: none;
  color: var(--accent);
}

.unknown-summary strong {
  color: var(--foreground);
  font-variant-numeric: tabular-nums;
}

.unknown-summary small {
  margin-inline-start: 8px;
  font-size: 11.5px;
}

@media (max-width: 850px) {
  .activity-charts {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
