import { describe, it, expect, vi, beforeEach } from "vitest";

const { cmdInvokeMock } = vi.hoisted(() => ({ cmdInvokeMock: vi.fn() }));
vi.mock("@/utils/command", () => ({ cmdInvoke: cmdInvokeMock }));

import { runPreflight, isPreflightEnabled } from "./preflight";

function makeAppconfig(overrides: Partial<RowAppconfigType> = {}): RowAppconfigType {
  const emptyMod = () => ({ clientPath: "", serverPath: "", serverIds: [], serverArr: [] });
  return {
    id: 1,
    projectId: 1,
    projectName: "Demo",
    environment: 1,
    msBuildPath: "C:\\MSBuild.exe",
    dllMode: "全部",
    dllModeValue: null,
    buildMode: "Release",
    configItemsJson: "{}",
    configItems: {
      webApiHost: emptyMod(),
      scheduleServer: emptyMod(),
      webClient: emptyMod(),
      wpfClient: { ...emptyMod(), serverId: null, serverName: null, isCompress: 0, generateDirJson: "", compressFileJson: "" },
      spcMonitor: emptyMod(),
      isRebuild: 1,
      isBackup: 1,
      isNewVersion: false,
    },
    ...overrides,
  };
}

describe("runPreflight", () => {
  beforeEach(() => vi.clearAllMocks());

  it("isPreflightEnabled 缺省按开启处理，为 0 时关闭", () => {
    expect(isPreflightEnabled(null)).toBe(true);
    expect(isPreflightEnabled({} as ConfigItemsType)).toBe(true);
    expect(isPreflightEnabled({ isPreflight: 0 } as ConfigItemsType)).toBe(false);
    expect(isPreflightEnabled({ isPreflight: 1 } as ConfigItemsType)).toBe(true);
  });

  it("未配置任何服务且 MSBuild 不存在时返回 errorCount = 2", async () => {
    cmdInvokeMock.mockResolvedValueOnce({ code: -1, data: "路径不存在" });
    const report = await runPreflight({
      appconfig: makeAppconfig(),
      resolveServer: async () => null,
      checkRemoteService: false,
      checkMsBuild: true,
    });
    expect(report.passed).toBe(false);
    expect(report.errorCount).toBe(2);
  });

  it("checkMsBuild=false 且移除的服务会被 statusMap 跳过，多服务共用服务器 SSH 只测一次", async () => {
    cmdInvokeMock.mockResolvedValueOnce({ code: 0, data: true }); // server_connection

    const server: RowServerType = {
      id: 10, projectId: 1, projectName: "Demo", name: "App-01", os: 1, ip: "10.0.0.1", port: 22, account: "root", pwd: "pwd", description: null,
    };
    const cfg = makeAppconfig({ msBuildPath: "" });
    cfg.configItems.webApiHost = {
      clientPath: "D:\\out\\api",
      serverPath: null,
      serverIds: [10],
      serverArr: [{ id: 10, name: "App-01", serverPathArr: [{ label: "", value: [{ identity: "ApiSvc", path: "D:\\svc\\api" }] }] }],
    };
    cfg.configItems.webClient = {
      clientPath: "D:\\out\\web",
      serverPath: null,
      serverIds: [10],
      serverArr: [{ id: 10, name: "App-01", serverPathArr: [{ label: "", value: [{ identity: "WebSvc", path: "D:\\svc\\web" }] }] }],
    };
    // 被移除的服务配置了失效服务器 99，但应被 statusMap 跳过
    cfg.configItems.spcMonitor = {
      clientPath: "D:\\out\\spc",
      serverPath: null,
      serverIds: [99],
      serverArr: [{ id: 99, name: "Dead", serverPathArr: [] }],
    };

    const report = await runPreflight({
      appconfig: cfg,
      resolveServer: async (id) => (id === 10 ? server : null),
      checkRemoteService: false,
      checkMsBuild: false,
      statusMap: {
        webApiHost: "pending",
        scheduleServer: "pending",
        webClient: "pending",
        wpfClient: "pending",
        spcMonitor: "removed",
      },
    });
    expect(report.passed).toBe(true);
    expect(cmdInvokeMock.mock.calls.filter((c) => c[0] === "exists")).toHaveLength(0);
    expect(cmdInvokeMock.mock.calls.filter((c) => c[0] === "server_connection")).toHaveLength(1);
  });

  it("WpfClient 旧单服务器字段归一化且不修改原配置对象", async () => {
    cmdInvokeMock.mockResolvedValueOnce({ code: 0, data: true });
    const server: RowServerType = {
      id: 20, projectId: 1, projectName: "Demo", name: "Wpf-01", os: 1, ip: "10.0.0.2", port: 22, account: "root", pwd: "pwd", description: null,
    };
    const cfg = makeAppconfig({ msBuildPath: "" });
    cfg.configItems.wpfClient = {
      clientPath: "D:\\out\\wpf",
      serverPath: "D:\\wpf-live",
      serverId: 20,
      serverName: "Wpf-01",
      serverIds: [],
      serverArr: [],
      isCompress: 0,
      generateDirJson: "",
      compressFileJson: "",
    };

    const report = await runPreflight({
      appconfig: cfg,
      resolveServer: async (id) => (id === 20 ? server : null),
      checkRemoteService: false,
      checkMsBuild: false,
    });
    expect(report.passed).toBe(true);
    // 严格只读：不能污染入参的 serverArr
    expect(cfg.configItems.wpfClient.serverArr).toHaveLength(0);
  });

  it("configItems 为空时返回结构化预检错误而不是抛异常", async () => {
    const report = await runPreflight({
      appconfig: makeAppconfig({ configItems: null as unknown as ConfigItemsType }),
      resolveServer: async () => null,
      checkRemoteService: false,
      checkMsBuild: true,
    });
    expect(report.passed).toBe(false);
    expect(report.errorCount).toBe(1);
    expect(report.items[0].id).toBe("config");
  });
});
