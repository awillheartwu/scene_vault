import { flushPromises, mount, shallowMount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

const registerLeave = vi.hoisted(() => vi.fn());
vi.mock("vue-router", () => ({ onBeforeRouteLeave: registerLeave, useRouter: () => ({ push: vi.fn() }), useRoute: () => ({ query: {} }) }));
vi.mock("@/lib/toast", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/composables/useProjectEngineBadges", () => ({ useProjectEngineBadges: () => ({ engineVersions: {}, refreshEngineBadges: vi.fn() }) }));
vi.mock("@/lib/version-api", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/version-api")>(),
  versionApi: { createVersion: vi.fn(), getOverview: vi.fn(), setDialogueTotal: vi.fn(), deleteVersion: vi.fn() },
}));
vi.mock("@/lib/capture-api", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/capture-api")>(),
  captureApi: {
    listProjects: vi.fn(), listSourceDirectories: vi.fn(),
    getAppSettings: async () => ({ autoSaveNotes: false }),
    getProjectNote: async (projectId: string, projectVersionId: string | null) => ({
      projectId, projectVersionId, content: "", contentRevision: 1,
    }),
  },
}));
vi.mock("@/lib/external-connector-api", async (importOriginal) => {
  const api = await importOriginal<typeof import("@/lib/external-connector-api")>();
  return {
    ...api,
    externalConnectorApi: {
      listProfiles: vi.fn(),
      getProjectSyncOverview: vi.fn(),
      previewVersionPush: vi.fn(),
      pushVersion: vi.fn(),
    },
  };
});

import DialogueTotalDialog from "@/components/version/DialogueTotalDialog.vue";
import ExternalSyncPanel from "@/components/version/ExternalSyncPanel.vue";
import VersionEditDialog from "@/components/version/VersionEditDialog.vue";
import ProjectExternalBindingPanel from "@/components/version/ProjectExternalBindingPanel.vue";
import PlaySessionPanel from "@/components/version/PlaySessionPanel.vue";
import ProjectSelect from "@/components/project/ProjectSelect.vue";
import { playSessionApi, type PlaySession } from "@/lib/play-session-api";
import Versions from "@/pages/Versions.vue";
import { externalConnectorApi, externalVersionWork, type ProjectExternalSyncOverview, type VersionExternalSync } from "@/lib/external-connector-api";
import { captureApi } from "@/lib/capture-api";
import { versionApi, type ProjectVersion, type ProjectVersionOverview } from "@/lib/version-api";

function version(id: string, versionLabel: string, dialogueCount: number | null): ProjectVersion {
  return {
    id, versionLabel, dialogueCount, projectId: "project", normalizedKey: "", labelSource: "manual",
    scriptVersion: null, dialogueCountSource: dialogueCount === null ? null : "manual",
    sourceDirectoryName: null, status: "archived", isActive: false, sortOrder: 0, createdAt: "", updatedAt: "",
  };
}

function sync(id: string, overrides: Partial<VersionExternalSync> = {}): VersionExternalSync {
  return {
    id, projectId: "project", projectVersionId: id, profileId: "test", targetWorkId: null,
    targetWorkTitle: null, targetWorkSlug: null, usesVersionWork: false, externalVersionId: null,
    lastRedirectedFromVersionId: null, svRevision: 0, pendingSnapshotJson: null,
    pendingContentFingerprint: null, pendingDeliveryUncertain: false, lastPushedRevision: null, lastAdoptedRevision: null,
    lastPushStatus: null, lastHttpStatus: null, lastErrorCode: null, lastErrorMessage: null,
    lastPushedAt: null, createdAt: "", updatedAt: "", ...overrides,
  };
}

function overview(defaultWork: string, versions: VersionExternalSync[]): ProjectExternalSyncOverview {
  return {
    projectId: "project", profileId: "test", versions,
    boundWork: {
      id: "binding", projectId: "project", profileId: "test", externalWorkId: defaultWork,
      externalWorkSlug: null, externalWorkTitle: defaultWork, editorialStatus: null, boundAt: "", updatedAt: "",
    },
  };
}

describe("手选对话数合计", () => {
  function prepareVersion() {
    const release = version("s3", "S3", 100);
    let projectOverview: ProjectVersionOverview = {
      projectId: "project", activeVersionId: "s3", totalVersionCount: 1, totalArchivedCaptureCount: 0,
      totalArchivedBytes: 0, unassignedCaptureCount: 0, unassignedArchivedCaptureCount: 0,
      unassignedArchivedBytes: 0, totalRawPlaySeconds: 0, totalIdleDeductionSeconds: 0,
      totalEffectivePlaySeconds: 0, unassignedPlaySessionCount: 0, unassignedEffectivePlaySeconds: 0,
      activePlaySessionId: null, installations: [], dialogueTotalVersionIds: null,
      versions: [{
        version: release, totalCaptureCount: 0, archivedCaptureCount: 0, personCaptureCount: 0,
        sceneCaptureCount: 0, privateCaptureCount: 0, unclassifiedCaptureCount: 0, unarchivedCaptureCount: 0,
        archivedBytes: 0, archivedBytesKnownCount: 0, installationCount: 0, presentInstallationCount: 0,
        includedMetricsInstallationCount: 0, includedMetricsMeasuredCount: 0, hasNoteContent: false,
        hasUnsyncedNote: false, noteRemotePath: null, playSessionCount: 0, totalRawPlaySeconds: 0,
        totalIdleDeductionSeconds: 0, totalEffectivePlaySeconds: 0, activePlaySessionId: null,
      }],
    };
    vi.mocked(captureApi.listProjects).mockResolvedValue([{
      id: "project", name: "Offline", description: null, coverAssetId: null, coverCaptureItemId: null,
      lastSourceDirectory: null, lastDestinationDirectory: null, destinationDirectory: null, createdAt: "", updatedAt: "",
    }]);
    vi.mocked(captureApi.listSourceDirectories).mockResolvedValue([]);
    vi.mocked(versionApi.getOverview).mockImplementation(async () => projectOverview);
    vi.mocked(versionApi.setDialogueTotal).mockImplementation(async (_, ids) => {
      projectOverview = { ...projectOverview, dialogueTotalVersionIds: ids };
    });
  }

  it("删除选中版本前单独确认总览草稿，取消后保留原稿", async () => {
    prepareVersion();
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    const wrapper = shallowMount(Versions, { global: { stubs: { NoteEditorPanel: false } } });
    try {
      await flushPromises();
      const scope = wrapper.get<HTMLSelectElement>(".sv-note-scope-select");
      expect(scope.element.value).toBe("s3");
      await scope.setValue("");
      await flushPromises();
      await wrapper.get(".sv-note-editor").setValue("总览草稿");
      await wrapper.get(".version-detail-actions .danger").trigger("click");
      await flushPromises();
      expect(confirm).toHaveBeenCalledTimes(1);
      expect(confirm).toHaveBeenCalledWith(expect.stringContaining("切换后会丢失未保存草稿"));
      expect(versionApi.deleteVersion).not.toHaveBeenCalled();
      expect(wrapper.get<HTMLTextAreaElement>(".sv-note-editor").element.value).toBe("总览草稿");
    } finally {
      wrapper.unmount();
      confirm.mockRestore();
    }
  });

  it("版本页按需开启离线合计，删除代表包前说明合计影响", async () => {
    prepareVersion();
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    const wrapper = shallowMount(Versions, {
      global: { stubs: {
        DialogueTotalDialog: false,
        Dialog: { props: ["open"], template: '<div v-if="open"><slot /></div>' },
        DialogContent: { template: "<div><slot /></div>" },
      } },
    });
    try {
      await flushPromises();
      expect(wrapper.find(".metric-ratio-total").exists()).toBe(false);
      expect(wrapper.find(".sv-dialogue-form").exists()).toBe(false);
      await wrapper.get('[aria-label="配置对话数合计"]').trigger("click");
      await wrapper.get('.sv-dialogue-form input[type="checkbox"]').setValue(true);
      await wrapper.get(".sv-dialogue-form").trigger("submit");
      await flushPromises();
      expect(versionApi.setDialogueTotal).toHaveBeenCalledWith("project", ["s3"]);
      expect(wrapper.get(".metric-value--ratio").text()).toMatch(/100\s*\/\s*100/);
      const deleteButton = wrapper.get(".version-detail-actions .danger");
      await deleteButton.trigger("click");
      expect(confirm).toHaveBeenCalledWith(expect.stringContaining("正在参与已选对话数合计"));
      expect(versionApi.deleteVersion).not.toHaveBeenCalled();
      await deleteButton.trigger("click");
      await flushPromises();
      expect(versionApi.deleteVersion).toHaveBeenCalledWith("project", "s3", false, true);
    } finally {
      wrapper.unmount();
      confirm.mockRestore();
    }
  });

  it("离线区分缺测和实测零，并列出当前发行包与已知小计", () => {
    const zero = version("zero", "空包", 0);
    const unknown = version("unknown", "旧包", null);
    const wrapper = mount(DialogueTotalDialog, {
      props: {
        open: true,
        versions: [zero, unknown],
        currentVersion: zero,
        selectedIds: ["zero", "unknown"],
        works: {},
        saving: false,
      },
      global: { stubs: { Dialog: { template: "<div><slot /></div>" }, DialogContent: { template: "<div><slot /></div>" }, DialogTitle: { template: "<h2><slot /></h2>" }, DialogDescription: { template: "<p><slot /></p>" } } },
    });
    expect(wrapper.text()).toContain("当前发行包 · 空包0 条");
    expect(wrapper.text()).toContain("已知小计");
    expect(wrapper.get('[aria-label="组成清单"]').text()).toContain("旧包");
    expect(wrapper.get('[aria-label="组成清单"]').text()).toContain("尚未测量");
    expect(wrapper.get('[role="status"]').text()).toContain("未测版本 · 旧包");
    expect(wrapper.find('[aria-label="按目标作品小计"]').exists()).toBe(false);
  });

  it("按锁定目标、项目默认和版本例外解析作品并显示小计", async () => {
    const releases = [version("s12", "S1+S2", 12000), version("s3", "S3", 8000), version("spin", "番外篇", 3500)];
    const binding = overview("WORK-A", []).boundWork;
    const works = {
      s12: externalVersionWork(sync("s12", { svRevision: 1, lastPushedRevision: 1, targetWorkId: "WORK-A" }), binding)!,
      s3: externalVersionWork(null, binding)!,
      spin: externalVersionWork(sync("spin", { usesVersionWork: true, targetWorkId: "WORK-B" }), binding)!,
    };
    const wrapper = mount(DialogueTotalDialog, {
      props: {
        open: true,
        versions: releases,
        currentVersion: releases[1]!,
        selectedIds: releases.map((item) => item.id),
        works,
        saving: false,
      },
      global: { stubs: { Dialog: { template: "<div><slot /></div>" }, DialogContent: { template: "<div><slot /></div>" }, DialogTitle: { template: "<h2><slot /></h2>" }, DialogDescription: { template: "<p><slot /></p>" } } },
    });
    const groups = wrapper.get('[aria-label="按目标作品小计"]');
    expect(groups.text()).toContain(`WORK-A${(20000).toLocaleString()} 条`);
    expect(groups.text()).toContain(`WORK-B${(3500).toLocaleString()} 条`);
    expect(wrapper.text()).toMatch(new RegExp(`已选合计\\s*${(23500).toLocaleString()} 条`));
    const withUnknown = [...releases, version("unknown", "未关联旧包", null)];
    await wrapper.setProps({ open: false });
    await wrapper.setProps({ open: true, versions: withUnknown, selectedIds: withUnknown.map((item) => item.id) });
    expect(groups.text()).toContain("未绑定作品");
    expect(wrapper.text()).toContain("已知小计");
  });

  it("普通版本创建维持原流程，勾选多个旧包后一次提交替换", async () => {
    const dialogStubs = { Dialog: { template: "<div><slot /></div>" }, DialogContent: { template: "<div><slot /></div>" } };
    const wrapper = mount(VersionEditDialog, {
      props: { open: true, projectId: "project", version: null },
      global: { stubs: { ...dialogStubs, DialogTitle: true, DialogDescription: true } },
    });
    expect(wrapper.find("details").exists()).toBe(false);
    expect(wrapper.get('[type="submit"]').text()).toBe("创建版本");
    const old = [version("s1", "S1", 10), version("s2", "S2", 20)];
    await wrapper.setProps({ dialogueRepresentatives: old });
    await wrapper.get('input[placeholder^="例如 v0.18"]').setValue("S1+S2");
    for (const checkbox of wrapper.get("details").findAll('input[type="checkbox"]')) await checkbox.setValue(true);
    vi.mocked(versionApi.createVersion).mockResolvedValue(version("s12", "S1+S2", 30));
    expect(wrapper.get('[type="submit"]').text()).toBe("创建并替换");
    await wrapper.get("form").trigger("submit");
    await flushPromises();
    expect(versionApi.createVersion).toHaveBeenCalledWith(expect.objectContaining({
      versionLabel: "S1+S2", replaceDialogueTotalVersionIds: ["s1", "s2"],
    }));
  });
});

describe("版本推送目标", () => {
  it("预览给出完整路径，待发状态锁定选择并仅允许重放", async () => {
    const api = vi.mocked(externalConnectorApi);
    api.listProfiles.mockResolvedValue([{
      id: "test", name: "Test", environmentLabel: "test", baseUrl: "https://test.invalid",
      tokenPrefix: null, enabled: true, isDefault: true, lastHealthStatus: null, lastHealthProtocolVersion: null,
      lastHealthMessage: null, lastHealthCheckedAt: null, createdAt: "", updatedAt: "", hasSecret: true,
    }]);
    api.getProjectSyncOverview.mockResolvedValue(overview("WORK-A", [sync("sequel", {
      targetWorkId: "WORK-B", targetWorkTitle: "续作示例", usesVersionWork: true,
      externalVersionId: "remote-sequel", svRevision: 1, pendingSnapshotJson: "{}", pendingDeliveryUncertain: true, lastPushStatus: "pending",
    })]));
    api.previewVersionPush.mockResolvedValue({
      svVersionId: "sequel", localVersionLabel: "续作 v1", targetWorkTitle: "续作示例", usesVersionWork: true,
      payload: { workId: "WORK-B", versionId: "remote-sequel", dialogueCount: 3500 },
      sanitizationWarnings: [], contentFingerprint: "fixture", isReplay: true, nextRevision: 1, willCreateDraftWork: false,
    });
    const wrapper = mount(ExternalSyncPanel, {
      attachTo: document.body,
      props: { projectId: "project", projectVersionId: "sequel", projectName: "Game", versionLabel: "续作 v1" },
    });
    try {
      await flushPromises();
      await wrapper.findAll("button").find((button) => button.text() === "脱敏预览")!.trigger("click");
      await flushPromises();
      expect(wrapper.get('[aria-label="推送目标路径"]').text()).toMatch(/续作 v1 → 续作示例\s*（WORK-B） → remote-sequel · 版本单独指定/);
      expect(wrapper.text()).not.toContain("强制新修订重推");
      expect(wrapper.text()).toContain("原样重放待发快照");
      await wrapper.get('[aria-label="配置版本推送目标"]').trigger("click");
      await flushPromises();
      const dialog = document.body.querySelector('[role="dialog"]')!;
      expect(dialog.querySelector("select")?.disabled).toBe(true);
      expect(dialog.textContent).toContain("目标已锁定");
    } finally {
      wrapper.unmount();
    }
  });
});

describe("项目与版本切换", () => {
  it("版本页拦截未保存导航，切项目加载中及失败后不显示原概览", async () => {
    vi.mocked(captureApi.listProjects).mockResolvedValue([
      { id: "project", name: "A" }, { id: "next", name: "B" },
    ] as Awaited<ReturnType<typeof captureApi.listProjects>>);
    vi.mocked(captureApi.listSourceDirectories).mockResolvedValue([]);
    let fail!: (error: Error) => void;
    vi.mocked(versionApi.getOverview).mockResolvedValueOnce({
      projectId: "project", versions: [], installations: [], dialogueTotalVersionIds: null,
      totalArchivedCaptureCount: 0, totalArchivedBytes: 0, totalVersionCount: 0,
      totalEffectivePlaySeconds: 0, totalIdleDeductionSeconds: 0,
      unassignedCaptureCount: 0, unassignedArchivedCaptureCount: 0,
      unassignedPlaySessionCount: 0, unassignedEffectivePlaySeconds: 0,
      unassignedArchivedBytes: 0, activePlaySessionId: null, activeVersionId: null, totalRawPlaySeconds: 0,
    }).mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
    const confirmLeaveScope = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
    const wrapper = shallowMount(Versions, {
      global: { stubs: {
        PageHeader: { template: '<header><slot name="actions" /></header>' },
        NoteEditorPanel: { template: "<div />", methods: { confirmLeaveScope } },
      } },
    });
    try {
      await flushPromises();
      expect(wrapper.find(".versions-summary-strip").exists()).toBe(true);
      expect(await registerLeave.mock.calls[0][0]()).toBe(false);
      wrapper.getComponent(ProjectSelect).vm.$emit("update:modelValue", "next");
      await flushPromises();
      expect(wrapper.find(".versions-summary-strip").exists()).toBe(false);
      fail(new Error("概览读取失败"));
      await flushPromises();
      expect(wrapper.text()).toContain("概览读取失败");
      expect(wrapper.find(".versions-summary-strip").exists()).toBe(false);
    } finally {
      wrapper.unmount();
    }
  });

  it("切换版本立即移除旧记录，加载失败后也不能操作旧记录", async () => {
    let fail!: (error: Error) => void;
    const list = vi.spyOn(playSessionApi, "listSessions").mockResolvedValueOnce([{
      id: "old", status: "completed", trackingMode: "manual", note: "旧记录",
      rawDurationSeconds: 120, effectiveDurationSeconds: 120, idleDeductionSeconds: 0,
      startedAtKnown: false,
    } as PlaySession]).mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
    const wrapper = mount(PlaySessionPanel, {
      props: { projectId: "project", projectVersionId: "old", versions: [] },
    });
    try {
      await flushPromises();
      expect(wrapper.get(".session-row").text()).toContain("旧记录");
      await wrapper.setProps({ projectVersionId: "new" });
      expect(wrapper.find(".session-row").exists()).toBe(false);
      fail(new Error("记录读取失败"));
      await flushPromises();
      expect(wrapper.get(".play-error").text()).toContain("记录读取失败");
      expect(wrapper.find(".session-actions").exists()).toBe(false);
    } finally {
      list.mockRestore();
      wrapper.unmount();
    }
  });
});

for (const binding of [true, false]) {
  it((binding ? "绑定" : "同步") + "档案读取失败可重试，确认空档案后才显示离线", async () => {
    vi.mocked(externalConnectorApi.listProfiles)
      .mockRejectedValueOnce(new Error("档案损坏")).mockResolvedValueOnce([]);
    const props = { projectId: "project", projectName: "Game" };
    const wrapper = binding
      ? shallowMount(ProjectExternalBindingPanel, { props })
      : shallowMount(ExternalSyncPanel, { props: { ...props, projectVersionId: "v1", versionLabel: "V1" } });
    await flushPromises();
    expect(wrapper.get('[role="alert"]').text()).toContain("档案损坏");
    expect(wrapper.text()).not.toContain("纯本地离线");
    await wrapper.get('[role="alert"] button').trigger("click");
    await flushPromises();
    expect(wrapper.text()).toContain("纯本地离线");
    wrapper.unmount();
  });
}
