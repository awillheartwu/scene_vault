import { readonly, shallowRef, watch, type Ref } from "vue";
import type { Project } from "@/lib/capture-api";

export const CURRENT_PROJECT_KEY = "scene-vault.capture.project";
type ProjectIdentity = Pick<Project, "id" | "name">;

const selection = shallowRef<ProjectIdentity | null>(null);
export const currentProject = readonly(selection);

export function rememberCurrentProject(project: ProjectIdentity) {
  selection.value = { id: project.id, name: project.name };
  localStorage.setItem(CURRENT_PROJECT_KEY, project.id);
}

export function clearCurrentProject() {
  selection.value = null;
  localStorage.removeItem(CURRENT_PROJECT_KEY);
}

export function syncCurrentProject(projectId: Ref<string>, projects: Ref<Project[]>) {
  watch(
    () => projects.value.find((project) => project.id === projectId.value),
    (project) => {
      if (project) rememberCurrentProject(project);
    },
    { immediate: true },
  );
}
