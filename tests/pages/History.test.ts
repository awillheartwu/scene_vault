import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { query, getOverview } = vi.hoisted(() => ({
  query: {} as Record<string, string>, getOverview: vi.fn(),
}));
vi.mock("vue-router", () => ({ useRoute: () => ({ query }) }));
vi.mock("@/lib/version-api", async (original) => ({
  ...await original<typeof import("@/lib/version-api")>(), versionApi: { getOverview },
}));

const { api, engineApi, eventHandlers, listenMock } = vi.hoisted(() => {
  const eventHandlers = new Map<string, (event: { payload: unknown }) => void>();
  return {
    api: {
    getCaptureFaceRoi: vi.fn(async () => null),
    setCaptureFaceRoi: vi.fn(),
    listCaptureResetCandidates: vi.fn(async () => ['a', 'b']),
    previewCaptureReset: vi.fn(),
    discardCaptureReset: vi.fn(async () => {}),
    listProjects: vi.fn(),
    listProjectOverviews: vi.fn(),
    listSessions: vi.fn(),
    listCharacters: vi.fn(),
    listHistory: vi.fn(),
    getAppSettings: vi.fn(),
    readThumbnail: vi.fn(),
    readImage: vi.fn(),
    recordClientEvent: vi.fn(async () => {}),
    retry: vi.fn(),
    previewCaptureDeletion: vi.fn(),
    deleteCaptureItem: vi.fn(),
    revealPath: vi.fn(),
    listDebugLogs: vi.fn(),
    getLogStatus: vi.fn(),
    },
    engineApi: { getCaptureMetadata: vi.fn() },
    eventHandlers,
    listenMock: vi.fn(
      async (name: string, handler: (event: { payload: unknown }) => void) => {
        eventHandlers.set(name, handler);
        return () => {
          eventHandlers.delete(name);
        };
      },
    ),
  };
});

vi.mock("@tauri-apps/api/event", () => ({
  listen: listenMock,
}));

vi.mock("@/lib/capture-api", () => ({
  captureApi: api,
  engineApi,
  captureStatusLabel: (status: string) => status,
  pathFileName: (path: string) => path.split(/[\\/]/).pop() || path,
  pathMimeType: () => "image/png",
  revealPath: api.revealPath,
}));

import History from "@/pages/History.vue";
import ProjectSelect from "@/components/project/ProjectSelect.vue";

const project = {
  id: "project-1",
  name: "P",
  description: null,
  coverAssetId: null,
  coverCaptureItemId: null,
  lastSourceDirectory: null,
  lastDestinationDirectory: null,
  destinationDirectory: "D:\\Archive",
  createdAt: "2026-08-01T00:00:00Z",
  updatedAt: "2026-08-01T00:00:00Z",
};
const otherProject = {
  ...project,
  id: "project-2",
  name: "Other",
};
const session = {
  id: "session-1",
  projectId: project.id,
  status: "active",
  startedAt: "2026-08-01T00:00:00Z",
  endedAt: null,
  createdAt: "",
  updatedAt: "",
};

function entry(id: string, capturedAt: string) {
  return {
    id,
    projectId: project.id,
    projectName: "P",
    sessionStatus: "active",
    sessionId: session.id,
    characterId: null,
    classification: "scene",
    characterName: null,
    assetId: null,
    sourcePath: `D:\\s\\${id}.png`,
    annotatedPath: null,
    avatarPath: null,
    destinationPath: null,
    destinationAvatarPath: null,
    status: "completed",
    faceBoxJson: null,
    errorMessage: null,
    failureStage: null,
    attemptCount: 0,
    nextRetryAt: null,
    processingWarningsJson: "[]",
    capturedAt,
    processedAt: null,
    archivedAt: null,
    createdAt: capturedAt,
    updatedAt: capturedAt,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  delete query.version;
  delete query.projectId;
  getOverview.mockReset().mockResolvedValue({ versions: [] });
  engineApi.getCaptureMetadata.mockReset().mockResolvedValue(null);
  eventHandlers.clear();
  listenMock.mockImplementation(
    async (name: string, handler: (event: { payload: unknown }) => void) => {
      eventHandlers.set(name, handler);
      return () => {
        eventHandlers.delete(name);
      };
    },
  );
  localStorage.clear();
  api.listProjects.mockResolvedValue([project]);
  api.listProjectOverviews.mockReset().mockResolvedValue([]);
  api.listSessions.mockResolvedValue([session]);
  api.listCharacters.mockResolvedValue([]);
  api.getAppSettings.mockResolvedValue({ showPrivateByDefault: false });
  api.readThumbnail.mockResolvedValue(new ArrayBuffer(4));
  api.readImage.mockResolvedValue(new ArrayBuffer(4));
  api.listHistory.mockResolvedValue({ entries: [entry("1", "2026-08-01T00:00:00Z")], total: 1 });
  api.listDebugLogs.mockResolvedValue({ records: [], matchedCount: 0, truncated: false });
  api.getLogStatus.mockResolvedValue({
    directory: "C:\\Logs\\Scene Vault",
    fileCount: 1,
    totalBytes: 512,
    retentionDays: 14,
    maxFileBytes: 5 * 1024 * 1024,
    maxArchivedFiles: 20,
  });
});

describe("History project continuity", () => {
  it("opens the project currently selected by Capture and Workbench", async () => {
    localStorage.setItem("scene-vault.capture.project", otherProject.id);
    api.listProjects.mockResolvedValue([project, otherProject]);
    const wrapper = mount(History);
    await flushPromises();

    expect(wrapper.getComponent(ProjectSelect).props("modelValue")).toBe(otherProject.id);
    expect(wrapper.get(".project-select-trigger .project-select-name").text()).toBe(otherProject.name);
    expect(api.listSessions).toHaveBeenCalledWith(otherProject.id);
    expect(api.listCharacters).toHaveBeenCalledWith(otherProject.id);
    expect(api.listHistory).toHaveBeenCalledWith(
      expect.objectContaining({ projectId: otherProject.id }),
    );
    wrapper.unmount();
  });

  it("falls back to the first available project when the saved project was deleted", async () => {
    localStorage.setItem("scene-vault.capture.project", "deleted-project");
    const wrapper = mount(History);
    await flushPromises();

    expect(api.listHistory).toHaveBeenCalledWith(
      expect.objectContaining({ projectId: project.id }),
    );
    expect(localStorage.getItem("scene-vault.capture.project")).toBe(project.id);
    wrapper.unmount();
  });
});

describe("History capture toolbar", () => {
  it("selects a row for reset when selection mode is active", async () => {
    api.listHistory.mockResolvedValue({
      entries: [entry("1", "2026-08-01T00:00:00Z"), entry("2", "2026-08-01T00:01:00Z")],
      total: 2,
    });
    const wrapper = mount(History);
    await flushPromises();

    const actions = wrapper.get(".history-reset-actions");
    await actions.get("summary").trigger("click");
    await actions.get(".reset-menu-content button").trigger("click");
    const row = wrapper.findAll(".history-row")[0];
    await row.trigger("click");

    expect(row.classes()).toContain("reset-selected");
    expect((row.get("input").element as HTMLInputElement).checked).toBe(true);
    expect(actions.text()).toContain("结束多选");
    expect(row.get(".history-row-select").element.children).toHaveLength(5);
    expect(row.findAll(".history-media span").map((line) => line.text())).toEqual(["原图 —", "归档 —"]);

    await actions.findAll("button").find((button) => button.text() === "取消")!.trigger("click");
    expect(wrapper.find("input.history-selection").exists()).toBe(false);
    wrapper.unmount();
  });

});

describe("History content tabs", () => {
  it("switches from screenshot history to the inline debug log panel", async () => {
    const wrapper = mount(History, { attachTo: document.body });
    try {
      await flushPromises();
      expect(wrapper.find(".history-workspace").exists()).toBe(true);

      const logTab = wrapper.findAll('[data-slot="tabs-trigger"]')
        .find((tab) => tab.text().includes("调试日志"));
      expect(logTab).toBeDefined();
      await logTab?.trigger("mousedown", { button: 0, ctrlKey: false });
      await flushPromises();

      expect(wrapper.find(".debug-log-panel").exists()).toBe(true);
      expect(wrapper.find(".history-workspace").exists()).toBe(false);
      expect(api.listDebugLogs).toHaveBeenCalledOnce();
    } finally {
      wrapper.unmount();
    }
  });
});

describe("History pagination", () => {
  it("loads the requested page and switches page sizes", async () => {
    api.listHistory.mockResolvedValue({ entries: [], total: 120 });
    const wrapper = mount(History);
    await flushPromises();

    expect(api.listHistory).toHaveBeenCalledWith(expect.objectContaining({ limit: 100, offset: 0 }));
    expect(wrapper.text()).toContain("共 120 条");

    await wrapper.get('[aria-label="下一页"]').trigger("click");
    await flushPromises();
    expect(api.listHistory).toHaveBeenLastCalledWith(expect.objectContaining({ offset: 100 }));

    const select = wrapper.get(".pagination-size select");
    await select.setValue("50");
    await flushPromises();
    expect(api.listHistory).toHaveBeenLastCalledWith(expect.objectContaining({ limit: 50, offset: 0 }));

    wrapper.unmount();
  });
});

describe("History context menu", () => {
  function menuItems() {
    return Array.from(document.body.querySelectorAll('[role="menuitem"]')) as HTMLElement[];
  }

  it("selects the row on right-click and reveals the source image", async () => {
    api.listHistory.mockResolvedValue({
      entries: [
        entry("1", "2026-08-01T00:00:00Z"),
        entry("2", "2026-08-02T00:00:00Z"),
      ],
      total: 2,
    });
    const wrapper = mount(History);
    await flushPromises();

    const rows = wrapper.findAll(".history-row");
    await rows[1].trigger("contextmenu", { clientX: 100, clientY: 60 });
    await flushPromises();

    const menu = document.body.querySelector('[role="menu"]');
    expect(menu).not.toBeNull();
    expect(menu!.textContent).toContain("查看详情");
    expect(menu!.textContent).toContain("显示原图");
    expect(rows[1].classes()).toContain("selected");

    const revealItem = menuItems().find((item) => item.textContent?.includes("显示原图"));
    expect(revealItem).toBeDefined();
    revealItem!.click();
    await flushPromises();
    expect(api.revealPath).toHaveBeenCalledWith("D:\\s\\2.png");
    wrapper.unmount();
  });

  it("opens the detail panel from the context menu", async () => {
    api.listHistory.mockResolvedValue({
      entries: [entry("1", "2026-08-01T00:00:00Z")],
      total: 1,
    });
    const wrapper = mount(History, { attachTo: document.body });
    await flushPromises();

    await wrapper.find(".history-row").trigger("contextmenu", { clientX: 100, clientY: 60 });
    await flushPromises();
    const detailItem = menuItems().find((item) => item.textContent?.includes("查看详情"));
    detailItem!.click();
    await flushPromises();

    expect(wrapper.find(".detail-preview").exists()).toBe(true);
    wrapper.unmount();
  });

  it("hides reprocess for recognized captures without annotation", async () => {
    api.listHistory.mockResolvedValue({
      entries: [
        {
          ...entry("9", "2026-08-09T00:00:00Z"),
          classification: "person",
          annotatedPath: null,
          faceBoxJson: '{"x":10,"y":20,"width":30,"height":40}',
        },
      ],
      total: 1,
    });
    const wrapper = mount(History);
    await flushPromises();

    await wrapper.find(".history-row").trigger("contextmenu", { clientX: 100, clientY: 60 });
    await flushPromises();
    expect(document.body.querySelector('[role="menu"]')!.textContent).not.toContain("重新识别");
    wrapper.unmount();
  });

  it("offers reprocess for degraded person captures", async () => {
    api.listHistory.mockResolvedValue({
      entries: [
        {
          ...entry("9", "2026-08-09T00:00:00Z"),
          classification: "person",
          annotatedPath: null,
        },
      ],
      total: 1,
    });
    const wrapper = mount(History);
    await flushPromises();

    await wrapper.find(".history-row").trigger("contextmenu", { clientX: 100, clientY: 60 });
    await flushPromises();
    expect(document.body.querySelector('[role="menu"]')!.textContent).toContain("重新识别");

    const reprocessItem = menuItems().find((item) => item.textContent?.includes("重新识别"));
    reprocessItem!.click();
    await flushPromises();
    expect(api.retry).toHaveBeenCalledWith("9");
    wrapper.unmount();
  });
});

describe("History responsive detail", () => {
  afterEach(() => {
    if (typeof window.matchMedia === "function") {
      delete (window as { matchMedia?: typeof window.matchMedia }).matchMedia;
    }
  });

  it("auto-opens a focus-trapped detail drawer on row selection and closes it without losing selection", async () => {
    window.matchMedia = vi.fn(
      (query: string): MediaQueryList =>
        ({
          matches: false,
          media: query,
          onchange: null,
          addListener: vi.fn(),
          removeListener: vi.fn(),
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
          dispatchEvent: vi.fn(),
        }) as MediaQueryList,
    ) as unknown as typeof window.matchMedia;

    api.listHistory.mockResolvedValue({
      entries: [entry("1", "2026-08-01T00:00:00Z"), entry("2", "2026-08-02T00:00:00Z")],
      total: 2,
    });
    const wrapper = mount(History);
    try {
      await flushPromises();

      expect(document.body.querySelector(".responsive-detail-panel.is-drawer")).toBeNull();

      const rows = wrapper.findAll(".history-row");
      expect(rows).toHaveLength(2);
      await rows[1].trigger("click");
      await flushPromises();

      const drawer = document.body.querySelector(".responsive-detail-panel.is-drawer");
      expect(drawer).not.toBeNull();
      expect(drawer?.getAttribute("role")).toBe("dialog");
      expect(drawer?.getAttribute("aria-labelledby")).not.toBeNull();
      const labelledBy = drawer?.getAttribute("aria-labelledby");
      expect(labelledBy && document.getElementById(labelledBy)?.textContent).toContain("2.png");
      expect(drawer?.textContent).toContain("2.png");
      expect(rows[1].classes()).toContain("selected");

      const close = document.body.querySelector<HTMLButtonElement>('[aria-label="关闭详情"]');
      expect(close).not.toBeNull();
      close?.click();
      await flushPromises();

      expect(document.body.querySelector(".responsive-detail-panel.is-drawer")).toBeNull();
      expect(rows[1].classes()).toContain("selected");

      await rows[1].trigger("click");
      await flushPromises();
      expect(document.body.querySelector(".responsive-detail-panel.is-drawer")).not.toBeNull();

      await rows[0].trigger("click");
      await flushPromises();
      expect(document.body.querySelector(".responsive-detail-panel.is-drawer")?.textContent).toContain("1.png");
    } finally {
      wrapper.unmount();
    }
  });

  it("shows the detail as a static panel at wide layout and switches it on row selection", async () => {
    api.listHistory.mockResolvedValue({
      entries: [entry("1", "2026-08-01T00:00:00Z"), entry("2", "2026-08-02T00:00:00Z")],
      total: 2,
    });
    const wrapper = mount(History);
    try {
      await flushPromises();

      const panel = wrapper.find(".responsive-detail-panel.is-static");
      expect(panel.exists()).toBe(true);
      expect(panel.text()).toContain("1.png");
      expect(document.body.querySelector('[aria-label="关闭详情"]')).toBeNull();

      await wrapper.findAll(".history-row")[1].trigger("click");
      await flushPromises();

      expect(panel.text()).toContain("2.png");
      expect(document.body.querySelector(".responsive-detail-panel.is-drawer")).toBeNull();
    } finally {
      wrapper.unmount();
    }
  });
});

describe("History file specs and project badges", () => {
  it("keeps resolutions and all file issues within five row cells", async () => {
    api.listHistory.mockResolvedValue({
      entries: [{
        ...entry("1", "2026-08-01T00:00:00Z"),
        fileSize: 2048,
        sourceImage: { width: 3840, height: 2160, format: "png" },
        sourceFileState: "missing",
        destinationPath: "D:\\archive\\1.jpg",
        destinationFileState: "unavailable",
        destinationImage: {
          width: 1920, height: 1080, format: "jpeg", bytes: 1024,
          qualityKind: "quality", quality: 90, sizePolicy: "1080p",
          sizePolicyApplied: true, formatApplied: true,
        },
      }],
      total: 1,
    });
    const wrapper = mount(History);
    await flushPromises();
    const row = wrapper.get(".history-row-select");
    expect([...row.element.children].map((cell) => cell.className)).toEqual([
      "history-thumb", "history-main", "history-character", "history-media", "history-status",
    ]);
    expect(row.findAll(".history-media span").map((line) => line.text())).toEqual(["原图 3840×2160", "归档 1920×1080"]);
    expect(row.findAll(".history-status .file-state-chip").map((chip) => chip.text())).toEqual(["原图缺失", "归档图不可用"]);
    expect(wrapper.get(".history-detail dl").text()).toContain("3840×2160 · PNG · 2.0 KB");
    expect(wrapper.get(".history-detail dl").text()).toContain("1920×1080 · JPEG q90 · 1.0 KB");
    wrapper.unmount();
  });

  it("uses project overview badges independently of row selection and refreshes them on menu open", async () => {
    api.listProjects.mockResolvedValue([project, otherProject]);
    api.listProjectOverviews.mockResolvedValue([
      { projectId: project.id, engine: "renpy", engineVersions: "8.4.1" },
      { projectId: otherProject.id, engine: null, engineVersions: "8.0" },
    ]);
    api.listHistory.mockResolvedValue({
      entries: [entry("1", "2026-08-01T00:00:00Z"), entry("2", "2026-08-02T00:00:00Z")],
      total: 2,
    });
    const wrapper = mount(History);
    await flushPromises();
    const select = wrapper.getComponent(ProjectSelect);
    expect(select.props("engineVersions")).toEqual({ [project.id]: ["8.4.1"] });
    expect(select.get(".project-select-trigger .renpy-badge").text()).toBe("Ren'Py 8");
    expect(wrapper.find(".history-detail .renpy-badge").exists()).toBe(false);
    expect(engineApi.getCaptureMetadata).not.toHaveBeenCalled();
    expect(eventHandlers.has("capture:engine-metadata-updated")).toBe(false);
    const overviewCalls = api.listProjectOverviews.mock.calls.length;
    const historyCalls = api.listHistory.mock.calls.length;
    await wrapper.findAll(".history-row")[1].trigger("click");
    await flushPromises();
    expect(api.listProjectOverviews).toHaveBeenCalledTimes(overviewCalls);
    expect(select.get(".project-select-trigger .renpy-badge").text()).toBe("Ren'Py 8");

    api.listProjectOverviews.mockResolvedValue([
      { projectId: project.id, engine: "renpy", engineVersions: "7.8.6, 8.4.1" },
    ]);
    select.vm.$emit("open");
    await flushPromises();
    expect(api.listProjectOverviews).toHaveBeenCalledTimes(overviewCalls + 1);
    expect(select.get(".project-select-trigger .renpy-badge").text()).toBe("Ren'Py 7/8");
    expect(select.get(".project-select-trigger .renpy-badge").attributes("title")).toBe("7.8.6、8.4.1");
    expect(api.listHistory).toHaveBeenCalledTimes(historyCalls);

    select.vm.$emit("update:modelValue", otherProject.id);
    await flushPromises();
    expect(select.props("modelValue")).toBe(otherProject.id);
    expect(select.find(".project-select-trigger .renpy-badge").exists()).toBe(false);
    expect(api.listHistory).toHaveBeenLastCalledWith(expect.objectContaining({ projectId: otherProject.id }));
    expect(localStorage.getItem("scene-vault.capture.project")).toBe(otherProject.id);
    expect(engineApi.getCaptureMetadata).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it("discards an older project overview reply after refreshing the menu", async () => {
    const older = [{ projectId: project.id, engine: "renpy", engineVersions: "8.4.1" }];
    let resolveOlder!: (value: typeof older) => void;
    api.listProjectOverviews.mockResolvedValue([
      { projectId: project.id, engine: "renpy", engineVersions: "7.8.6" },
    ]).mockReturnValueOnce(new Promise<typeof older>((resolve) => { resolveOlder = resolve; }));
    const wrapper = mount(History);
    try {
      await flushPromises();
      const select = wrapper.getComponent(ProjectSelect);
      expect(select.find(".renpy-badge").exists()).toBe(false);
      select.vm.$emit("open");
      await flushPromises();
      expect(select.get(".project-select-trigger .renpy-badge").attributes("title")).toBe("7.8.6");
      resolveOlder(older);
      await flushPromises();
      expect(select.get(".project-select-trigger .renpy-badge").attributes("title")).toBe("7.8.6");
    } finally {
      resolveOlder(older);
      wrapper.unmount();
    }
  });

  it("keeps the last project badge when an optional overview refresh fails", async () => {
    api.listProjectOverviews.mockResolvedValue([
      { projectId: project.id, engine: "renpy", engineVersions: null },
    ]);
    const wrapper = mount(History);
    await flushPromises();
    const select = wrapper.getComponent(ProjectSelect);
    expect(select.get(".project-select-trigger .renpy-badge").text()).toBe("Ren'Py");
    expect(select.get(".project-select-trigger .renpy-badge").attributes("title")).toBeUndefined();
    api.listProjectOverviews.mockRejectedValueOnce(new Error("overview unavailable"));
    select.vm.$emit("open");
    await flushPromises();
    expect(select.get(".project-select-trigger .renpy-badge").text()).toBe("Ren'Py");
    expect(wrapper.get(".history-row").text()).toContain("1.png");
    wrapper.unmount();
  });
});

describe("History capture purge events", () => {
  it("reloads the current history query when a capture is purged", async () => {
    api.listHistory.mockResolvedValue({
      entries: [entry("1", "2026-08-01T00:00:00Z")],
      total: 1,
    });
    const wrapper = mount(History);
    await flushPromises();
    const callsBefore = api.listHistory.mock.calls.length;

    const handler = eventHandlers.get("capture:item-purged");
    expect(handler).toBeDefined();
    handler!({ payload: { captureItemId: "1" } });
    await flushPromises();

    expect(api.listHistory.mock.calls.length).toBeGreaterThan(callsBefore);
    wrapper.unmount();
  });
});

describe("History deletion menu", () => {
  function menuItems() {
    return Array.from(document.body.querySelectorAll('[role="menuitem"]')) as HTMLElement[];
  }

  it("offers removing a completed history entry and opens the confirmation", async () => {
    api.listHistory.mockResolvedValue({
      entries: [entry("1", "2026-08-01T00:00:00Z")],
      total: 1,
    });
    api.previewCaptureDeletion.mockResolvedValue({
      captureCount: 1,
      destinationFileCount: 1,
      localDerivedFileCount: 0,
      sourceFilesPreserved: 1,
    });
    const wrapper = mount(History);
    await flushPromises();

    await wrapper.find(".history-row").trigger("contextmenu", { clientX: 100, clientY: 60 });
    await flushPromises();
    expect(document.body.querySelector('[role="menu"]')!.textContent).toContain("从 Scene Vault 移除");

    menuItems()
      .find((entry) => entry.textContent?.includes("从 Scene Vault 移除"))!
      .click();
    await flushPromises();

    const dialog = document.body.querySelector('[role="dialog"]');
    expect(dialog!.textContent).toContain("目标文件");
    const checkbox = dialog!.querySelector('input[type="checkbox"]') as HTMLInputElement;
    expect(checkbox.checked).toBe(true);
    wrapper.unmount();
  });
});

it('keeps checked pictures when navigating to another page',async()=>{
 api.listHistory.mockImplementation(async ({offset})=>({entries:[entry(offset ? '2' : '1','2026-08-01T00:00:00Z')],total:120}));
 const wrapper=mount(History);await flushPromises();
 await wrapper.get('.history-reset-actions summary').trigger('click');
 await wrapper.get('.reset-menu-content button').trigger('click');
 await wrapper.get('.history-row').trigger('click');
 await wrapper.get('[aria-label="下一页"]').trigger('click');await flushPromises();
 expect(wrapper.get('.history-reset-actions').text()).toContain('已选 1 张');
 await wrapper.get('.history-row').trigger('click');
 expect(wrapper.get('.history-reset-actions').text()).toContain('已选 2 张');wrapper.unmount();
});

describe("截图项目与版本筛选", () => {
  it.each(["release", "unassigned"])("保留路由版本 %s", async (version) => {
    Object.assign(query, { projectId: otherProject.id, version });
    api.listProjects.mockResolvedValue([project, otherProject]);
    getOverview.mockResolvedValue({ versions: [{ version: { id: "release", versionLabel: "V1" } }] });
    const wrapper = mount(History);
    await flushPromises();
    expect(api.listSessions).toHaveBeenCalledTimes(1);
    expect(api.listHistory).toHaveBeenCalledTimes(1);
    expect(api.listHistory).toHaveBeenCalledWith(expect.objectContaining({
      projectId: otherProject.id,
      projectVersionId: version === "release" ? version : null,
      unassignedVersionOnly: version === "unassigned",
    }));
    wrapper.unmount();
  });

  it("晚到的旧项目筛选不会替换角色或重载列表", async () => {
    let finish!: (rows: unknown[]) => void;
    api.listProjects.mockResolvedValue([project, otherProject]);
    api.listCharacters.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
      .mockResolvedValueOnce([{ id: "new", name: "新角色" }]);
    const wrapper = mount(History);
    await flushPromises();
    wrapper.getComponent(ProjectSelect).vm.$emit("update:modelValue", otherProject.id);
    await flushPromises();
    finish([{ id: "old", name: "旧角色" }]);
    await flushPromises();
    expect(wrapper.get(".history-filters").text()).toContain("新角色");
    expect(wrapper.get(".history-filters").text()).not.toContain("旧角色");
    expect(api.listHistory).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("没有项目时不发出筛选或列表请求", async () => {
    api.listProjects.mockResolvedValue([]);
    const wrapper = mount(History);
    await flushPromises();
    expect(api.listSessions).not.toHaveBeenCalled();
    expect(api.listHistory).not.toHaveBeenCalled();
    expect(wrapper.find(".history-empty").exists()).toBe(true);
    wrapper.unmount();
  });
});
