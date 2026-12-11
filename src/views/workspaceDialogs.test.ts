import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { nextTick } from "vue";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Local from "./backups/components/restoreLocalDialog.vue";
import Remote from "./backups/components/restoreRemoteDialog.vue";
import Backup from "./backups/components/restoreDialog.vue";
import Papers from "./papersPublish/index.vue";
import Generate from "./home/components/generatePublishDialog.vue";

const mock = vi.hoisted(() => ({
  invoke: vi.fn(), open: vi.fn(), root: "", insertRestore: vi.fn(), settings: vi.fn(),
}));
vi.mock("vue", async (original) => ({
  ...await original<typeof import("vue")>(), useSSRContext: () => ({ modules: new Set() }),
  onBeforeMount: vi.fn(), onBeforeUnmount: vi.fn(),
}));
vi.mock("@/router/index", () => ({ default: {} }));
vi.mock("@/i18n/index", () => ({ i18n: {} }));
vi.mock("@/utils/command", () => ({ cmdInvoke: mock.invoke, wrapWinCmd: (s: string) => s }));
vi.mock("@tauri-apps/api", () => ({ path: { appLocalDataDir: () => mock.root, appDataDir: () => mock.root } }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mock.open }));
vi.mock("@/database/restore/index", () => ({ useRestoreDb: () => ({ insertRestore: mock.insertRestore }) }));
vi.mock("@/utils/deployTaskRecorder", () => ({ createDeployRecorder: async () => null }));
vi.mock("@/utils/publishSettings", () => ({ loadPublishSettings: mock.settings, getRetryArgs: () => ({}) }));
vi.mock("element-plus", () => ({ ElMessage: { warning: vi.fn(), error: vi.fn(), success: vi.fn(), info: vi.fn() } }));

const id = "00000000-0000-4000-8000-000000000001";
beforeEach(async () => {
  vi.clearAllMocks();
  mock.root = await mkdtemp(join(tmpdir(), "phase2-dialog-"));
  await Promise.all(["src", "target", "tempUpload"].map((dir) => mkdir(join(mock.root, dir))));
  mock.insertRestore.mockResolvedValue({ code: 0 });
});
afterEach(async () => {
  await rm(mock.root, { recursive: true, force: true });
});

function setup(component: any, emit = vi.fn()) {
  let exposed: any;
  const state = component.setup({}, { expose: (api: unknown) => { exposed = api; }, emit });
  for (const key of Object.keys(state)) {
    if (/LogContentRef$/.test(key)) state[key].value = { scrollHeight: 0 };
  }
  return { state, exposed };
}

it.each([["本机", Local], ["远程", Remote], ["备份", Backup]] as const)(
  "%s还原在认领冲突时不调用文件或远程命令，空闲时释放 owner", async (_, component) => {
    const { exposed } = setup(component);
    const form = { projectName: "隔离", environment: 1,
      webApiHost: component === Local ? { serverConfigs: [{ backupPath: join(mock.root, "src"), publishPath: join(mock.root, "target") }] } : null,
    };
    if (component === Backup) exposed.openDialog({ ...form, id: 1, backupItems: {} });
    else exposed.openDialog(1, form);
    await nextTick();
    mock.invoke.mockResolvedValueOnce({ code: -1, data: "WorkspaceBusy: held by test" });
    expect(await exposed.autoRestore()).toMatchObject({ success: false, message: expect.stringContaining("WorkspaceBusy") });
    expect(mock.invoke.mock.calls.map(([name]) => name)).toEqual(["workspace_acquire"]);
    expect(mock.settings).not.toHaveBeenCalled();
    mock.invoke.mockClear();
    mock.invoke.mockImplementation(async (name) => ({ code: 0, data: name === "workspace_acquire" ? id : null }));
    expect(await exposed.autoRestore()).toMatchObject({ success: true });
    expect(mock.invoke.mock.calls.at(-1)).toEqual(["workspace_finish", { request: { operationId: id, outcome: "completed" } }]);
  }
);

it("选包首次冲突时没有创建、清理或解压暂存目录", async () => {
  mock.open.mockResolvedValue(join(mock.root, "sample.smom"));
  mock.invoke.mockResolvedValue({ code: -1, data: "WorkspaceBusy: held by test" });
  await setup(Papers).state.onSelectPublishFile();
  expect(mock.invoke.mock.calls.map(([name]) => name)).toEqual(["workspace_acquire"]);
});

it("生成发布包最终目标冲突时不移动归档", async () => {
  const { state } = setup(Generate);
  state.resetApplicationAssembly.value = false;
  state.state.ruleForm.projectName = "隔离";
  mock.open.mockResolvedValue(join(mock.root, "target"));
  mock.invoke.mockImplementation(async (name, args) => {
    if (name === "workspace_acquire") return args.request.parentId
      ? { code: -1, data: "WorkspaceBusy: destination" } : { code: 0, data: id };
    return { code: 0, data: true };
  });
  await state.onSubmit();
  expect(mock.invoke.mock.calls.some(([name]) => name === "zip_dir")).toBe(true);
  expect(mock.invoke.mock.calls.some(([name]) => name === "move_file")).toBe(false);
});

it("换包等待前次清理完成；等待期间再选包不会创建新的暂存目录", async () => {
  const { state } = setup(Papers);
  mock.open.mockResolvedValue(join(mock.root, "sample.smom"));
  const normal = async (name: string) => ({
    code: name === "exists" ? -1 : 0,
    data: name === "workspace_acquire" ? id : name === "read_content_to_file" ? '{"publishMode":0}' : true,
  });
  mock.invoke.mockImplementation(normal);
  await state.onSelectPublishFile();
  let resume!: () => void;
  const pending = new Promise<void>((done) => { resume = done; });
  mock.invoke.mockImplementation(async (name) => {
    if (name === "delete_paths") await pending;
    return normal(name);
  });
  const next = state.onSelectPublishFile();
  await vi.waitFor(() => expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "delete_paths")).toBe(true));
  await state.onSelectPublishFile();
  expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "workspace_acquire")).toHaveLength(1);
  resume();
  await next;
  expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "workspace_acquire")).toHaveLength(2);
});
it("等待父页提取程序集时持续占用，到生成结束只释放一次", async () => {
  let complete!: (ok: boolean) => void;
  const emit = vi.fn((event, operationId, done) => {
    if (event === "exec-application-assembly") {
      expect(operationId).toBe(id);
      complete = done;
    }
  });
  const { state } = setup(Generate, emit);
  state.resetApplicationAssembly.value = true;
  state.state.ruleForm.projectName = "隔离";
  mock.open.mockResolvedValue(null);
  mock.invoke.mockImplementation(async (name) => ({ code: 0, data: name === "workspace_acquire" ? id : true }));
  const run = state.onSubmit();
  await vi.waitFor(() => expect(complete).toBeTypeOf("function"));
  expect(mock.invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["workspace_acquire"]);
  complete(true);
  complete(true);
  await run;
  expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "workspace_finish")).toHaveLength(1);
  expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "zip_dir")).toHaveLength(1);
  expect(mock.invoke.mock.calls.find(([cmd]) => cmd === "zip_dir")?.[1].workspaceOperationId).toBe(id);
});
