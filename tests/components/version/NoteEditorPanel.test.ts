import { flushPromises, mount } from "@vue/test-utils";
import { beforeEach, expect, it, vi } from "vitest";
import NoteEditorPanel from "@/components/notes/NoteEditorPanel.vue";
import { toast } from "@/lib/toast";

const { api, listen } = vi.hoisted(() => ({
  api: {
    getProjectNote: vi.fn(),
    getAppSettings: vi.fn(async () => ({ autoSaveNotes: true })),
    updateProjectNote: vi.fn(),
    refreshProjectNote: vi.fn(),
    resolveProjectNoteConflict: vi.fn(),
  },
  listen: vi.fn(async (_name: string, _callback: (event: { payload: unknown }) => void) => vi.fn()),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@/lib/capture-api", () => ({ captureApi: api, pathFileName: (path: string) => path }));
vi.mock("@/lib/toast", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

const base = { projectId: "game", projectVersionId: null, content: "原文", contentRevision: 1 };
const latest = { ...base, content: "外部修改", contentRevision: 2 };

beforeEach(() => {
  api.getProjectNote.mockResolvedValue(base);
  api.refreshProjectNote.mockResolvedValue(latest);
});

async function openEditor() {
  const wrapper = mount(NoteEditorPanel, { props: { projectId: "game", versions: [] } });
  await flushPromises();
  return wrapper;
}

it("离开等待失焦保存，失败时保留草稿并阻止切换", async () => {
  let fail!: (error: Error) => void;
  api.updateProjectNote.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }));
  const wrapper = await openEditor();
  await wrapper.get("textarea").setValue("草稿");
  await wrapper.get("textarea").trigger("blur");
  const leaving = wrapper.vm.confirmLeaveScope();
  fail(new Error("保存失败"));
  expect(await leaving).toBe(false);
  expect(api.updateProjectNote).toHaveBeenCalledTimes(1);
  expect(wrapper.get("textarea").element.value).toBe("草稿");
  wrapper.unmount();
});

it("离开时保存失焦请求期间继续输入的内容", async () => {
  let finish!: (value: unknown) => void;
  api.updateProjectNote.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
    .mockResolvedValueOnce({ ...base, content: "第二稿", contentRevision: 3 });
  const wrapper = await openEditor();
  await wrapper.get("textarea").setValue("第一稿");
  await wrapper.get("textarea").trigger("blur");
  await wrapper.get("textarea").setValue("第二稿");
  const leaving = wrapper.vm.confirmLeaveScope();
  finish({ ...base, content: "第一稿", contentRevision: 2 });
  expect(await leaving).toBe(true);
  expect(api.updateProjectNote).toHaveBeenLastCalledWith("game", "第二稿", {
    projectVersionId: null, expectedRevision: 2,
  });
  wrapper.unmount();
});

it.each(["事件", "磁盘"])("%s更新和冲突重试都保留原修订，明确选择后才替换草稿", async (source) => {
  api.updateProjectNote.mockRejectedValue(new Error("外部更新"));
  const wrapper = await openEditor();
  await wrapper.get("textarea").setValue("我的草稿");
  if (source === "事件") listen.mock.calls[0][1]({ payload: latest });
  else await wrapper.vm.refreshFromDisk();
  await flushPromises();
  expect(wrapper.get(".sv-note-notice").text()).toContain("放弃草稿");
  for (let attempt = 0; attempt < 2; attempt++) {
    await wrapper.get(".sv-note-save").trigger("click");
    await flushPromises();
    expect(api.updateProjectNote).toHaveBeenNthCalledWith(attempt + 1, "game", "我的草稿", {
      projectVersionId: null, expectedRevision: 1,
    });
  }
  await wrapper.get(".sv-note-inline-btn").trigger("click");
  expect(wrapper.get("textarea").element.value).toBe(latest.content);
  wrapper.unmount();
});

it("明确确认覆盖时只提交已提示的最新修订", async () => {
  const wrapper = await openEditor();
  const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
  try {
    await wrapper.get("textarea").setValue("我的草稿");
    await wrapper.vm.refreshFromDisk();
    const overwrite = wrapper.findAll(".sv-note-inline-btn")[1];
    await overwrite.trigger("click");
    expect(api.updateProjectNote).not.toHaveBeenCalled();
    api.updateProjectNote.mockResolvedValueOnce({ ...base, content: "我的草稿", contentRevision: 3 });
    await overwrite.trigger("click");
    await flushPromises();
    expect(api.updateProjectNote).toHaveBeenCalledWith("game", "我的草稿", {
      projectVersionId: null, expectedRevision: 2,
    });
    expect(wrapper.find(".sv-note-notice").exists()).toBe(false);
  } finally {
    confirm.mockRestore();
    wrapper.unmount();
  }
});

it("保留本地写盘失败时展示真实错误", async () => {
  api.getProjectNote.mockResolvedValueOnce({ ...base, status: "conflict" });
  api.resolveProjectNoteConflict.mockResolvedValue({ ...base, status: "failed", errorMessage: "归档不可写" });
  const wrapper = await openEditor();
  await wrapper.get(".sv-note-conflict-btn.primary").trigger("click");
  await flushPromises();
  expect(wrapper.get(".sv-note-error").text()).toContain("归档不可写");
  expect(toast.success).not.toHaveBeenCalled();
  wrapper.unmount();
});

it("新作用域加载期间不保留可编辑的旧正文", async () => {
  const wrapper = await openEditor();
  let finish!: (value: unknown) => void;
  api.getProjectNote.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  await wrapper.setProps({ projectVersionId: "release" });
  await flushPromises();
  expect(wrapper.find("textarea:enabled").exists()).toBe(false);
  expect(wrapper.find(".sv-note-save:enabled").exists()).toBe(false);
  finish({ ...base, projectVersionId: "release", content: "版本正文" });
  await flushPromises();
  expect(wrapper.get("textarea").element.value).toBe("版本正文");
  wrapper.unmount();
});

it.each([true, false])("保存期间撤销回原文不会被覆盖（先收到事件 %s）", async (eventFirst) => {
  let finish!: (value: unknown) => void;
  api.updateProjectNote.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const wrapper = await openEditor();
  const editor = wrapper.get("textarea");
  await editor.setValue(latest.content);
  await wrapper.get(".sv-note-save").trigger("click");
  await editor.setValue(base.content);
  if (eventFirst) {
    listen.mock.calls[0][1]({ payload: latest });
    await flushPromises();
    expect(editor.element.value).toBe(base.content);
    expect(wrapper.find(".sv-note-notice").exists()).toBe(false);
  }
  finish(latest);
  await flushPromises();
  expect(editor.element.value).toBe(base.content);
  expect(wrapper.vm.dirty).toBe(true);
  api.updateProjectNote.mockResolvedValueOnce({ ...base, contentRevision: 3 });
  await wrapper.get(".sv-note-save").trigger("click");
  await flushPromises();
  expect(api.updateProjectNote).toHaveBeenLastCalledWith("game", base.content, {
    projectVersionId: null, expectedRevision: 2,
  });
  wrapper.unmount();
});

it("保留本地先持久化冲突草稿，再解决冲突，同步期间不误报外部更新", async () => {
  const conflict = { ...base, status: "conflict", conflictBackupPath: "backup.md" };
  const saved = { ...conflict, content: "修改稿", contentRevision: 2 };
  api.getProjectNote.mockResolvedValueOnce(conflict);
  let save!: (value: unknown) => void;
  let resolve!: (value: unknown) => void;
  api.updateProjectNote.mockImplementationOnce(() => new Promise(done => { save = done; }));
  api.resolveProjectNoteConflict.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
  const wrapper = await openEditor();
  await wrapper.get("textarea").setValue(saved.content);
  await wrapper.get(".sv-note-conflict-btn.primary").trigger("click");
  expect(api.updateProjectNote).toHaveBeenCalledWith("game", saved.content, {
    projectVersionId: null, expectedRevision: 1,
  });
  expect(api.resolveProjectNoteConflict).not.toHaveBeenCalled();
  listen.mock.calls[0][1]({ payload: saved });
  save(saved);
  await flushPromises();
  expect(wrapper.vm.note).toMatchObject(saved);
  expect(api.resolveProjectNoteConflict).toHaveBeenCalledWith("game", "keep_local", null);
  expect(wrapper.find(".sv-note-notice").exists()).toBe(false);
  expect(toast.success).not.toHaveBeenCalled();
  resolve({ ...saved, status: "synced", conflictBackupPath: null });
  await flushPromises();
  expect(wrapper.vm.note?.status).toBe("synced");
  expect(wrapper.get("textarea").element.value).toBe(saved.content);
  expect(toast.success).toHaveBeenCalledTimes(1);
  wrapper.unmount();
});

it("冲突草稿更新失败时保留输入并中止写盘", async () => {
  api.getProjectNote.mockResolvedValueOnce({ ...base, status: "conflict" });
  api.updateProjectNote.mockRejectedValueOnce(new Error("修订号冲突"));
  const wrapper = await openEditor();
  await wrapper.get("textarea").setValue("修改稿");
  await wrapper.get(".sv-note-conflict-btn.primary").trigger("click");
  await flushPromises();
  expect(wrapper.get(".sv-note-error").text()).toContain("修订号冲突");
  expect(api.resolveProjectNoteConflict).not.toHaveBeenCalled();
  expect(wrapper.get("textarea").element.value).toBe("修改稿");
  expect(wrapper.vm.dirty).toBe(true);
  wrapper.unmount();
});
