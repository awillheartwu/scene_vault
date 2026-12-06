<script setup lang="ts">
import { ref, watch } from "vue";
import { Bell, CheckCircle2, CircleAlert, Clock, FileClock, Info } from "@lucide/vue";
import DebugLogPanel from "@/components/history/DebugLogPanel.vue";
import PlayHistoryPanel from "@/components/history/PlayHistoryPanel.vue";
import PageHeader from "@/components/layout/PageHeader.vue";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useToasts } from "@/lib/toast";

const TAB_KEY = "scene-vault.activity.tab";
const savedTab = localStorage.getItem(TAB_KEY);
const tab = ref(savedTab === "notifications" || savedTab === "logs" ? savedTab : "play");
watch(tab, (value) => localStorage.setItem(TAB_KEY, value));

const { recent } = useToasts();
const toastIcons = { success: CheckCircle2, error: CircleAlert, info: Info };
const toastLabels = { success: "成功", error: "失败", info: "提示" };
const notificationTime = new Intl.DateTimeFormat("zh-CN", {
  month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit",
  hourCycle: "h23",
});
</script>

<template>
  <section class="activity-page">
    <PageHeader title="历史" description="回看跨项目的游玩记录、应用通知和调试日志。" />

    <Tabs v-model="tab" class="activity-tabs">
      <TabsList aria-label="历史类别">
        <TabsTrigger value="play"><Clock :size="15" aria-hidden="true" />游玩记录</TabsTrigger>
        <TabsTrigger value="notifications"><Bell :size="15" aria-hidden="true" />通知</TabsTrigger>
        <TabsTrigger value="logs"><FileClock :size="15" aria-hidden="true" />调试日志</TabsTrigger>
      </TabsList>
      <TabsContent value="play" class="activity-tab">
        <PlayHistoryPanel v-if="tab === 'play'" />
      </TabsContent>
      <TabsContent value="notifications" class="activity-tab">
        <div class="notification-panel">
          <header class="notification-header">
            <span class="notification-caption">本次运行最近 50 条提示</span>
            <span v-if="recent.length" class="notification-count">{{ recent.length }} 条</span>
          </header>
          <p v-if="!recent.length" class="notification-empty">暂无通知记录</p>
          <ul v-else class="notification-list" aria-label="通知记录">
            <li v-for="item in recent" :key="item.id" class="notification-row" :data-type="item.type">
              <span class="notification-badge" :data-type="item.type">
                <component :is="toastIcons[item.type]" :size="13" aria-hidden="true" />
                {{ toastLabels[item.type] }}
              </span>
              <span class="notification-message">{{ item.message }}</span>
              <time :datetime="new Date(item.createdAt).toISOString()">{{ notificationTime.format(item.createdAt) }}</time>
            </li>
          </ul>
        </div>
      </TabsContent>
      <TabsContent value="logs" class="activity-tab">
        <DebugLogPanel v-if="tab === 'logs'" />
      </TabsContent>
    </Tabs>
  </section>
</template>

<style scoped>
.activity-page {
  display: flex;
  height: 100%;
  min-height: 0;
  flex-direction: column;
  padding: 26px 28px;
}

.activity-tabs {
  display: flex;
  min-height: 0;
  flex: 1;
  flex-direction: column;
  gap: 14px;
}

.activity-tabs :deep([data-slot="tabs-list"]) {
  width: fit-content;
  height: auto;
  flex: none;
  justify-content: flex-start;
  gap: 4px;
  padding: 4px;
  border: 1px solid color-mix(in srgb, var(--border) 85%, transparent);
  border-radius: 11px;
  background: color-mix(in srgb, var(--card) 75%, transparent);
  box-shadow: var(--inner-highlight);
}

.activity-tabs :deep([data-slot="tabs-trigger"]) {
  height: 34px;
  flex: none;
  gap: 7px;
  padding: 0 14px;
  border: 1px solid transparent;
  border-radius: 8px;
  color: var(--muted-foreground);
  font-size: 13px;
  font-weight: 500;
  transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease, border-color var(--motion-fast) ease, box-shadow var(--motion-fast) ease;
}

.activity-tabs :deep([data-slot="tabs-trigger"]:hover) {
  color: var(--foreground);
}

.activity-tabs :deep([data-slot="tabs-trigger"][data-state="active"]) {
  border-color: color-mix(in srgb, var(--accent) 28%, var(--border));
  background: var(--card);
  color: var(--accent);
  font-weight: 650;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.08), var(--inner-highlight);
}

.activity-tab {
  min-height: 0;
  flex: 1;
  margin-top: 0;
}

.activity-tab[data-state="active"] {
  display: flex;
}

.notification-panel {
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

.notification-header {
  display: flex;
  flex: none;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 12px 18px;
  border-bottom: 1px solid var(--border);
  background: color-mix(in srgb, var(--secondary) 55%, transparent);
}

.notification-caption {
  color: var(--muted-foreground);
  font-size: 12px;
  font-weight: 500;
}

.notification-count {
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--secondary);
  color: var(--muted-foreground);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
}

.notification-empty {
  padding: 36px 18px;
  margin: 0;
  color: var(--muted-foreground);
  font-size: 13px;
  text-align: center;
}

.notification-list {
  margin: 0;
  padding: 0;
  overflow: auto;
  list-style: none;
}

.notification-row {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: baseline;
  gap: 12px;
  padding: 12px 18px;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 70%, transparent);
  font-size: 13px;
  transition: background-color var(--motion-fast) ease;
}

.notification-row:hover {
  background: color-mix(in srgb, var(--accent) 4%, transparent);
}

.notification-row:last-child {
  border-bottom: none;
}

.notification-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent) 12%, transparent);
  color: var(--accent);
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}

.notification-badge[data-type="success"] {
  background: color-mix(in srgb, var(--ok) 14%, transparent);
  color: var(--ok);
}

.notification-badge[data-type="error"] {
  background: color-mix(in srgb, var(--destructive) 14%, transparent);
  color: var(--destructive);
}

.notification-message {
  color: var(--foreground);
  line-height: 1.5;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}

.notification-row time {
  color: var(--muted-foreground);
  font-size: 12px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
</style>
