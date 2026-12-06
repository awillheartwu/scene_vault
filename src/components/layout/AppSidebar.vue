<script setup lang="ts">
import { onMounted } from "vue";
import {
  Camera,
  FolderKanban,
  History,
  Images,
  Layers,
  Moon,
  Settings,
  Sun,
  UserRound,
  Vault,
} from "@lucide/vue";
import { captureApi } from "@/lib/capture-api";
import { CURRENT_PROJECT_KEY, currentProject, rememberCurrentProject } from "@/lib/current-project";
import { useAppStore } from "@/stores/app";
import { version as appVersion } from "../../../src-tauri/tauri.conf.json";

const appStore = useAppStore();

onMounted(async () => {
  const savedId = localStorage.getItem(CURRENT_PROJECT_KEY);
  if (!savedId || currentProject.value) return;
  try {
    const projects = await captureApi.listProjects();
    if (currentProject.value || localStorage.getItem(CURRENT_PROJECT_KEY) !== savedId) return;
    const project = projects.find((item) => item.id === savedId);
    if (project) rememberCurrentProject(project);
  } catch (error) {
    console.warn("读取当前项目失败", error);
  }
});

const groups = [
  {
    label: "全局导航",
    items: [
      { name: "项目", path: "/", icon: FolderKanban },
      { name: "历史", path: "/activity", icon: History },
    ],
  },
  {
    label: "当前项目",
    project: true,
    items: [
      { name: "捕获", path: "/capture", icon: Camera },
      { name: "人物", path: "/workbench", icon: UserRound },
      { name: "版本", path: "/versions", icon: Layers },
      { name: "截图", path: "/history", icon: Images },
    ],
  },
  {
    label: "应用设置",
    items: [{ name: "设置", path: "/settings", icon: Settings }],
  },
];
</script>

<template>
  <aside class="app-sidebar">
    <div class="sidebar-brand">
      <span class="brand-mark"><Vault :size="18" /></span>
      <span class="brand-copy">SCENE<br /><strong>VAULT</strong></span>
    </div>

    <div class="sidebar-navigation">
      <nav v-for="group in groups" :key="group.label" :aria-label="group.label">
        <div v-if="group.project" class="sidebar-current" :title="currentProject?.name ?? '未选项目'">
          <span>当前</span>
          <strong>{{ currentProject?.name ?? "未选项目" }}</strong>
        </div>
        <RouterLink
          v-for="item in group.items"
          :key="item.path"
          :to="item.path"
          class="sidebar-link"
          active-class="active"
          :aria-label="item.name"
          :data-label="item.name"
          :title="item.name"
        >
          <component :is="item.icon" :size="20" aria-hidden="true" />
          <span class="sidebar-label">{{ item.name }}</span>
        </RouterLink>
      </nav>
    </div>
    <div class="sidebar-footer">
      <span class="sidebar-footer-label" :title="`当前版本：${appVersion}`">v{{ appVersion }}</span>
      <button
        type="button"
        class="theme-toggle"
        :aria-label="appStore.theme === 'dark' ? '切换到浅色主题' : '切换到深色主题'"
        :title="appStore.theme === 'dark' ? '切换到浅色' : '切换到深色'"
        @click="appStore.toggleTheme()"
      >
        <Moon v-if="appStore.theme === 'dark'" :size="14" />
        <Sun v-else :size="14" />
      </button>
    </div>
  </aside>
</template>

<style scoped>
.sidebar-navigation { display: flex; flex-direction: column; gap: 12px; }
.sidebar-navigation > nav + nav { padding-top: 12px; border-top: 1px solid var(--sidebar-border); }
.sidebar-current {
  display: flex;
  min-width: 0;
  align-items: baseline;
  gap: 6px;
  padding: 0 6px 2px;
  color: var(--muted-foreground);
  font-size: 11px;
}
.sidebar-current > span { flex: none; }
.sidebar-current > strong { min-width: 0; overflow: hidden; color: var(--foreground); text-overflow: ellipsis; white-space: nowrap; }

@media (max-width: 1439px) {
  .sidebar-navigation { gap: 9px; }
  .sidebar-navigation > nav + nav { padding-top: 9px; }
  .sidebar-current { flex-direction: column; align-items: center; gap: 1px; padding-inline: 0; }
  .sidebar-current > strong { max-width: 100%; }
}
</style>
