import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  cmdInvoke: vi.fn(),
  getTfsById: vi.fn(),
  getGitById: vi.fn(),
  getDllFilesByChangedItems: vi.fn(),
}));

vi.mock("element-plus", () => ({
  ElLoading: { service: vi.fn(() => ({ close: vi.fn() })) },
}));
vi.mock("@/utils/other", () => ({
  removeSlash: (value: string) => String(value ?? "").replace(/\\/g, "/").replace(/\/+$/, ""),
  displayOs: (os: number) => (os === 2 ? "Linux" : "Windows"),
}));
vi.mock("@/utils/command", () => ({ cmdInvoke: mocks.cmdInvoke }));
vi.mock("@/database/teamFoundationServer/index", () => ({
  useTfsDb: () => ({ getTfsById: mocks.getTfsById }),
}));
vi.mock("@/database/git/index", () => ({
  useGitDb: () => ({ getGitById: mocks.getGitById }),
}));
vi.mock("@/database/appconfig/index", () => ({
  useAppconfigDb: () => ({ getAppconfigById: vi.fn() }),
}));
vi.mock("@/database/servers/index", () => ({
  useServerDb: () => ({ getServerById: vi.fn() }),
}));
vi.mock("@/utils/outPublishInfo", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/utils/outPublishInfo")>();
  return {
    ...actual,
    getDllFilesByChangedItems: mocks.getDllFilesByChangedItems,
  };
});

import { loadBackupItems } from "./backupAppconfig";

describe("loadBackupItems 缓存与同服务器聚合", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.getTfsById.mockResolvedValue({
      code: 0,
      msg: "",
      data: {
        data: {
          id: 1,
          tfsServerUrl: "http://tfs/col",
          tfsSourcePath: "$/SMOM",
          tfsLocalPath: "D:/src",
          tfvcPath: "tf.exe",
        },
      },
    });
    mocks.getDllFilesByChangedItems.mockResolvedValue(["A.dll", "B.dll"]);
    mocks.cmdInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "execute_local_command") {
        return { code: 0, msg: "", data: "edit $/SMOM/A.cs\n" };
      }
      if (cmd === "read_all_dlls") {
        return { code: 0, msg: "", data: ["D:/out/A.dll", "D:/out/C.dll"] };
      }
      if (cmd === "exists") {
        return { code: 0, msg: "", data: true };
      }
      if (cmd === "read_dlls_by_name") {
        return { code: 0, msg: "", data: ["A.dll"] };
      }
      return { code: 0, msg: "", data: [] };
    });
  });

  it("TFS 模式下同服务 6 条拆分 serverArr + 多服务：仅执行 1 次 tf history、1 次 webApiHost read_all_dlls，且合并为 1 个 BackupServerType", async () => {
    const snapshot = {
      id: 10,
      projectId: 1,
      projectName: "中恒-正式",
      environment: 3,
      dllMode: "TFS",
      dllModeValue: JSON.stringify({ id: 1, selectModel: "变更集", selectValue: [{ value: "100" }, { value: "101" }] }),
      configItems: {
        isNewVersion: false,
        backupBasePath: null,
        webApiHost: {
          clientPath: "D:/api",
          serverIds: [1, 1, 1, 1, 1, 1],
          serverArr: [
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s1", path: "D:/Publish/WebApiHost8031" }] }] },
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s2", path: "D:/Publish/WebApiHost8032" }] }] },
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s3", path: "D:/Publish/WebApiHost8033" }] }] },
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s4", path: "D:/Publish/WebApiHost8034" }] }] },
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s5", path: "D:/Publish/WebApiHost8035" }] }] },
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s6", path: "D:/Publish/WebApiHost8036" }] }] },
          ],
        },
        scheduleServer: {
          clientPath: "D:/sched",
          serverIds: [1],
          serverArr: [
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "sc1", path: "D:/Publish/Schedule8040" }] }] },
          ],
        },
        webClient: {
          clientPath: "D:/web",
          serverIds: [1],
          serverArr: [
            { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "wc1", path: "D:/Publish/WebClient8021" }] }] },
          ],
        },
        wpfClient: {
          clientPath: "D:/wpf",
          generateDirJson: '["Domain","UI"]',
          serverId: 1,
          serverName: "中恒-正式",
          serverPath: "D:/Publish/SmomUpdate",
          serverIds: [1],
          serverArr: [],
        },
        spcMonitor: { clientPath: "", serverIds: [], serverArr: [] },
      },
    } as any;

    const targets = [
      {
        key: "webApiHost",
        id: 1,
        name: "中恒-正式",
        paths: [
          "D:/Publish/WebApiHost8031",
          "D:/Publish/WebApiHost8032",
          "D:/Publish/WebApiHost8033",
          "D:/Publish/WebApiHost8034",
          "D:/Publish/WebApiHost8035",
          "D:/Publish/WebApiHost8036",
        ],
      },
      { key: "scheduleServer", id: 1, name: "中恒-正式", paths: ["D:/Publish/Schedule8040"] },
      { key: "webClient", id: 1, name: "中恒-正式", paths: ["D:/Publish/WebClient8021"] },
      { key: "wpfClient", id: 1, name: "中恒-正式", paths: ["D:/Publish/SmomUpdate"] },
    ] as any;

    const result = await loadBackupItems(10, "发布前备份", false, { snapshot, targets });

    expect(result).not.toBe(false);
    const tfsCalls = mocks.cmdInvoke.mock.calls.filter(([cmd]) => cmd === "execute_local_command");
    const apiDllCalls = mocks.cmdInvoke.mock.calls.filter(([cmd, args]) => cmd === "read_all_dlls" && args?.dir === "D:/api");
    expect(tfsCalls).toHaveLength(1);
    expect(apiDllCalls).toHaveLength(1);

    const apiServers = (result as RowBackupType).backupItems.webApiHost!;
    expect(apiServers).toHaveLength(1);
    expect(apiServers[0].backupPaths).toHaveLength(6);
    expect(apiServers[0].backupPaths[0].backFiles).toEqual(["A.dll"]);
    // 每个路径拥有独立数组引用
    expect(apiServers[0].backupPaths[0].backFiles).not.toBe(apiServers[0].backupPaths[1].backFiles);
  });

  it("服务无有效路径时严格懒计算，不触发任何命令调用（防退化守卫）", async () => {
    const snapshot = {
      id: 10,
      projectId: 1,
      projectName: "空路径测试",
      environment: 1,
      dllMode: "全部",
      dllModeValue: null,
      configItems: {
        isNewVersion: false,
        backupBasePath: null,
        webApiHost: {
          clientPath: "D:/api",
          serverIds: [1],
          serverArr: [{ id: 1, name: "S1", serverPathArr: [] }],
        },
        scheduleServer: { clientPath: "", serverIds: [], serverArr: [] },
        webClient: { clientPath: "", serverIds: [], serverArr: [] },
        wpfClient: { clientPath: "", serverIds: [], serverArr: [] },
        spcMonitor: { clientPath: "", serverIds: [], serverArr: [] },
      },
    } as any;

    await loadBackupItems(10, "测试", false, {
      snapshot,
      targets: [{ key: "webApiHost", id: 1, name: "S1", paths: [] }] as any,
    });

    expect(mocks.cmdInvoke).not.toHaveBeenCalled();
  });
});
