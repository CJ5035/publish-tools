import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPublishSignal, createStatusCtl } from "./publishFlowSupport";

const mocks = vi.hoisted(() => ({
  cmdInvoke: vi.fn(),
  leaseCommand: vi.fn(),
  createDeployRecorder: vi.fn(),
  getServerById: vi.fn(),
  loadBackupItems: vi.fn(),
  backupRemoteServer: vi.fn(),
  insertBackup: vi.fn(),
  safeJsonParse: vi.fn(),
  uploadServerFilesWithRetry: vi.fn(),
  isIncrementalUploadEnabled: vi.fn(),
  syncDirWithRetry: vi.fn(),
  prepareWpfReleaseArchive: vi.fn(),
  notifyWpfArchiveReady: vi.fn(),
  commitWpfRelease: vi.fn(),
  wpfArchiveFile: vi.fn(),
  wpfFinishArchiveRun: vi.fn(),
  wpfListArchiveRuns: vi.fn(),
  wpfPruneArchive: vi.fn(),
  sendNotification: vi.fn(),
  isPreflightEnabled: vi.fn(),
  runPreflight: vi.fn(),
  isPullLatestEnabled: vi.fn(),
  pullLatestCode: vi.fn(),
}));

vi.mock("@/utils/command", () => ({
  cmdInvoke: (name: string, args: unknown) => name.startsWith("workspace_")
    ? mocks.leaseCommand(name, args) : mocks.cmdInvoke(name, args),
}));
vi.mock("@tauri-apps/api", () => ({ path: { appDataDir: vi.fn() } }));
vi.mock("@tauri-apps/plugin-notification", () => ({ sendNotification: mocks.sendNotification }));
vi.mock("@/utils/other", () => ({
  removeSlash: (value: string) => value,
  displayEnvironment: (value: number) => String(value),
  displayOs: (value: string) => value,
}));
vi.mock("@/utils/formatTime", () => ({ formatDate: () => "2026-09-22" }));
vi.mock("@/utils/outPublishInfo", () => ({
  outPublishContents: vi.fn(),
  outDetaultPublishContents: vi.fn(),
  outPublishContentByDates: vi.fn(),
  outPublishContentByUsers: vi.fn(),
  getDllFilesByChangedItems: vi.fn(),
  getTfsChangedPath: vi.fn(),
}));
vi.mock("@/utils/deployTaskRecorder", () => ({ createDeployRecorder: mocks.createDeployRecorder }));
vi.mock("@/utils/wpfDllClassify", () => ({ classifyWpfDlls: vi.fn() }));
vi.mock("@/utils/publishSettings", () => ({
  getRetryArgs: () => ({}),
  isIncrementalUploadEnabled: mocks.isIncrementalUploadEnabled,
}));
vi.mock("@/utils/uploadServerFilesWithRetry", () => ({ uploadServerFilesWithRetry: mocks.uploadServerFilesWithRetry }));
vi.mock("@/utils/syncDirWithRetry", () => ({ syncDirWithRetry: mocks.syncDirWithRetry }));
vi.mock("@/utils/backupAppconfig", () => ({
  loadBackupItems: mocks.loadBackupItems,
  backupRemoteServer: mocks.backupRemoteServer,
}));
vi.mock("@/utils/safeJsonParse", () => ({ safeJsonParse: mocks.safeJsonParse }));
vi.mock("@/utils/wpfReleaseArtifacts", () => ({
  prepareWpfReleaseArchive: mocks.prepareWpfReleaseArchive,
  notifyWpfArchiveReady: mocks.notifyWpfArchiveReady,
  commitWpfRelease: mocks.commitWpfRelease,
  wpfArchiveFile: mocks.wpfArchiveFile,
  wpfFinishArchiveRun: mocks.wpfFinishArchiveRun,
  wpfListArchiveRuns: mocks.wpfListArchiveRuns,
  wpfPruneArchive: mocks.wpfPruneArchive,
}));
vi.mock("@/database/project/index", () => ({ useProjectDb: () => ({}) }));
vi.mock("@/database/servers/index", () => ({ useServerDb: () => ({ getServerById: mocks.getServerById }) }));
vi.mock("@/database/teamFoundationServer/index", () => ({ useTfsDb: () => ({}) }));
vi.mock("@/database/git/index", () => ({ useGitDb: () => ({}) }));
vi.mock("@/database/backups/index", () => ({ useBackupDb: () => ({ insertBackup: mocks.insertBackup }) }));
vi.mock("@/utils/preflight", () => ({
  isPreflightEnabled: mocks.isPreflightEnabled,
  runPreflight: mocks.runPreflight,
}));
vi.mock("@/utils/sourceControl", () => ({
  isPullLatestEnabled: mocks.isPullLatestEnabled,
  pullLatestCode: mocks.pullLatestCode,
}));

import {
  buildProjects,
  checkCanContinueHome,
  collectServiceFileSummary,
  getServerDetail,
  newPublishWpfClient,
  oneClickPublishing,
  projectPublish,
  publishBeforeBackup,
  publishWpfClient,
  serverPublish,
} from "./usePublishFlow";

const makeConfigItems = () => ({
  webApiHost: { clientPath: "D:/api", serverIds: [1], serverArr: [{ id: 1, name: "Api", serverPathArr: [] }] },
  scheduleServer: { clientPath: "", serverIds: [], serverArr: [] },
  webClient: { clientPath: "D:/web", serverIds: [2], serverArr: [{ id: 2, name: "Web", serverPathArr: [] }] },
  wpfClient: { clientPath: "", serverIds: [], serverArr: [], serverId: null, serverName: null, serverPath: "" },
  spcMonitor: { clientPath: "", serverIds: [], serverArr: [] },
  isBackup: 1,
  isNewVersion: false,
  isRebuild: 0,
});

const makeContext = (overrides: Record<string, unknown> = {}) => {
  const map = { webApiHost: "pending", scheduleServer: "pending", webClient: "pending", wpfClient: "pending", spcMonitor: "pending" } as any;
  const logger = { print: vi.fn(() => ({ content: { uploadFile: {} } })), clear: vi.fn(), logs: { value: [] } };
  return {
    projectId: 1,
    projectName: "测试项目",
    environment: 1,
    isScheduled: false,
    appconfig: { id: 1, dllMode: null, dllModeValue: null, configItems: makeConfigItems() },
    assemblyOutPath: "D:/out",
    logger,
    signal: createPublishSignal(),
    status: createStatusCtl(map, { webApiHost: "", scheduleServer: "", webClient: "", wpfClient: "", spcMonitor: "" }),
    generatePublishLog: { data: "", logs: "" },
    deployRecorder: null,
    ...overrides,
  } as any;
};

const successServer = (id: number) => ({ code: 0, msg: "", data: { data: { id, name: `服务器${id}` } } });

beforeEach(() => {
  vi.clearAllMocks();
  mocks.leaseCommand.mockImplementation(async (command: string) => ({
    code: 0, data: command === "workspace_acquire" ? "00000000-0000-4000-8000-000000000001"
      : command === "workspace_build_scopes" ? [] : null,
  }));
  mocks.cmdInvoke.mockResolvedValue({ code: 0, msg: "", data: [] });
  mocks.createDeployRecorder.mockResolvedValue({ step: vi.fn(), done: vi.fn(), finish: vi.fn(), setBackupId: vi.fn() });
  mocks.getServerById.mockImplementation(async (id: number) => successServer(id));
  mocks.backupRemoteServer.mockResolvedValue({ code: 0, msg: "", data: [] });
  mocks.insertBackup.mockResolvedValue({ code: 0, msg: "", data: 101 });
  mocks.uploadServerFilesWithRetry.mockResolvedValue({ code: 0, msg: "", data: true });
  mocks.isIncrementalUploadEnabled.mockReturnValue(true);
  mocks.syncDirWithRetry.mockResolvedValue({
    code: 0,
    msg: "",
    data: { total: 2, uploaded: 1, skipped: 1, bytes: 100, scanMs: 5, transferMs: 10 },
  });
  mocks.prepareWpfReleaseArchive.mockResolvedValue({
    runId: "run_test",
    projectName: "测试项目",
    environment: 1,
    serverId: 9,
    remotePath: "/srv/wpf",
    archiveDir: "D:/out/release-archive/WpfClient/9/run_test",
    status: "inProgress",
    pinned: false,
    files: [
      { path: "D:/out/release-archive/WpfClient/9/run_test/previous/Plugins.zip", fileName: "Plugins.zip", role: "previous", remotePath: "/srv/wpf/Plugins.zip", sha256: "old-hash", size: 12 },
      { path: "D:/out/release-archive/WpfClient/9/run_test/previous/Manifest.xml", fileName: "Manifest.xml", role: "previous", remotePath: "/srv/wpf/Manifest.xml", sha256: "old-manifest-hash", size: 12 },
    ],
    recoveryPaths: [],
    updatedAt: 0,
    finishedAt: null,
  });
  mocks.commitWpfRelease.mockResolvedValue({ status: "success", message: "success", lockPath: "", livePaths: [], stagedPaths: [], rollbackPaths: [], failedPaths: [], recoveryPaths: [], warnings: [] });
  mocks.wpfArchiveFile.mockResolvedValue({ code: 0, msg: "", data: { path: "D:/out/archive/candidate/Plugins.zip", fileName: "Plugins.zip", role: "candidate", remotePath: "/srv/wpf/Plugins.zip", sha256: "new-hash", size: 12 } });
  mocks.wpfFinishArchiveRun.mockResolvedValue({ code: 0, msg: "", data: {} });
  mocks.wpfListArchiveRuns.mockResolvedValue({ code: 0, msg: "", data: [] });
  mocks.wpfPruneArchive.mockResolvedValue({ code: 0, msg: "", data: { removedRuns: [], warnings: [] } });
  mocks.safeJsonParse.mockImplementation((value: string, fallback: unknown) => {
    try { return JSON.parse(value); } catch { return fallback; }
  });
  mocks.isPreflightEnabled.mockReturnValue(true);
  mocks.runPreflight.mockResolvedValue({ items: [], errorCount: 0, warnCount: 0, passed: true, durationMs: 1 });
  mocks.isPullLatestEnabled.mockReturnValue(true);
  mocks.pullLatestCode.mockResolvedValue({ code: 0, msg: "", data: { skipped: true } });
});

describe("projectPublish 发布前服务器校验", () => {
  it.each([false, true])("后续模块的失效服务器会在任何副作用前阻断（isScheduled=%s）", async (isScheduled) => {
    const ctx = makeContext({ isScheduled });
    const before = JSON.stringify(ctx.appconfig);
    mocks.getServerById.mockImplementation(async (id: number) => (id === 1 ? successServer(id) : { code: 0, msg: "", data: { data: {} } }));

    await expect(projectPublish(ctx)).resolves.toBe(false);

    expect(mocks.getServerById).toHaveBeenCalledWith(1);
    expect(mocks.getServerById).toHaveBeenCalledWith(2);
    expect(mocks.createDeployRecorder).not.toHaveBeenCalled();
    expect(mocks.cmdInvoke).not.toHaveBeenCalled();
    expect(mocks.loadBackupItems).not.toHaveBeenCalled();
    expect(mocks.backupRemoteServer).not.toHaveBeenCalled();
    expect(mocks.sendNotification).not.toHaveBeenCalled();
    expect(JSON.stringify(ctx.appconfig)).toBe(before);
    expect(ctx.status.map.webApiHost).toBe("pending");
    expect(ctx.status.map.webClient).toBe("pending");
  });

  it("配置整体缺失、空数组和 Wpf 旧 ID 缺失均在入口阻断", async () => {
    const missingConfig = makeContext();
    missingConfig.appconfig.configItems = undefined;
    const emptyArray = makeContext();
    emptyArray.appconfig.configItems.webApiHost.serverArr = [];
    const missingWpf = makeContext();
    missingWpf.appconfig.configItems.webApiHost.clientPath = "";
    missingWpf.appconfig.configItems.webClient.clientPath = "";
    missingWpf.appconfig.configItems.wpfClient.clientPath = "D:/wpf";

    await expect(projectPublish(missingConfig)).resolves.toBe(false);
    await expect(projectPublish(emptyArray)).resolves.toBe(false);
    await expect(projectPublish(missingWpf)).resolves.toBe(false);
    expect(mocks.createDeployRecorder).not.toHaveBeenCalled();
    expect(mocks.getServerById).not.toHaveBeenCalled();
  });

  it("重复服务器 ID 只查询一次", async () => {
    const ctx = makeContext();
    ctx.appconfig.configItems.webApiHost.serverArr.push({ id: 2, name: "重复 Web", serverPathArr: [] });
    mocks.getServerById.mockResolvedValue({ code: 0, msg: "", data: { data: {} } });

    await expect(projectPublish(ctx)).resolves.toBe(false);

    expect(mocks.getServerById).toHaveBeenCalledTimes(2);
    expect(mocks.getServerById.mock.calls.map(([id]) => id)).toEqual([1, 2]);
    expect(mocks.createDeployRecorder).not.toHaveBeenCalled();
  });

  it("数据库查询拒绝时记录校验失败并阻断", async () => {
    const ctx = makeContext();
    mocks.getServerById.mockRejectedValue(new Error("database unavailable"));

    await expect(projectPublish(ctx)).resolves.toBe(false);

    expect(ctx.logger.print).toHaveBeenCalledWith(expect.stringContaining("服务器校验失败"), "log-error");
    expect(mocks.createDeployRecorder).not.toHaveBeenCalled();
  });

  it("所有目标有效后才进入既有获取程序集和确认流程", async () => {
    const confirmBeforeUpload = vi.fn().mockResolvedValue(false);
    const ctx = makeContext({ confirmBeforeUpload });
    mocks.cmdInvoke.mockImplementation(async (name: string) =>
      name === "list_files_with_meta"
        ? { code: 0, msg: "", data: [{ name: "Api.dll", modifiedTime: "2026-09-22 09:00:00", size: 10 }] }
        : { code: 0, msg: "", data: [] });

    await expect(projectPublish(ctx)).resolves.toBe(false);

    expect(mocks.getServerById).toHaveBeenCalledTimes(2);
    expect(mocks.createDeployRecorder).toHaveBeenCalledTimes(1);
    expect(mocks.cmdInvoke).toHaveBeenCalled();
    expect(confirmBeforeUpload).toHaveBeenCalledTimes(1);
    expect(mocks.loadBackupItems).not.toHaveBeenCalled();
  });

  it("已发布或已移除模块的失效 ID 不参与本次入口查询", async () => {
    const ctx = makeContext();
    ctx.status.map.webApiHost = "published";
    ctx.status.map.webClient = "removed";

    await projectPublish(ctx);

    expect(mocks.getServerById).not.toHaveBeenCalled();
  });

  it("发布前预检失败时 projectPublish 立即返回 false 且不创建 deployRecorder", async () => {
    const ctx = makeContext();
    mocks.runPreflight.mockResolvedValueOnce({
      items: [{ id: "ssh-1", title: "服务器连通性[Api]", level: "error", detail: "连接失败" }],
      errorCount: 1,
      warnCount: 0,
      passed: false,
      durationMs: 5,
    });

    await expect(projectPublish(ctx)).resolves.toBe(false);

    expect(mocks.runPreflight).toHaveBeenCalledTimes(1);
    expect(mocks.createDeployRecorder).not.toHaveBeenCalled();
  });

  it("关闭 isPreflight 时跳过 runPreflight 继续发布流程", async () => {
    const confirmBeforeUpload = vi.fn().mockResolvedValue(false);
    const ctx = makeContext({ confirmBeforeUpload });
    mocks.isPreflightEnabled.mockReturnValue(false);
    mocks.cmdInvoke.mockImplementation(async (name: string) =>
      name === "list_files_with_meta"
        ? { code: 0, msg: "", data: [{ name: "Api.dll", modifiedTime: "2026-09-22 09:00:00", size: 10 }] }
        : { code: 0, msg: "", data: [] });

    await expect(projectPublish(ctx)).resolves.toBe(false);

    expect(mocks.runPreflight).not.toHaveBeenCalled();
    expect(mocks.createDeployRecorder).toHaveBeenCalledTimes(1);
  });
});

describe("oneClickPublishing 获取最新代码", () => {
  it("预检通过后获取最新代码失败（冲突）时返回 false，不进入编译/发布", async () => {
    const ctx = makeContext();
    mocks.pullLatestCode.mockResolvedValueOnce({ code: 1, msg: "存在冲突", data: { skipped: false } });

    await expect(oneClickPublishing(ctx)).resolves.toBe(false);

    expect(mocks.runPreflight).toHaveBeenCalledTimes(1);
    expect(mocks.pullLatestCode).toHaveBeenCalledTimes(1);
    expect(mocks.createDeployRecorder).not.toHaveBeenCalled();
  });

  it("拉取完成后响应中途停止信号（抛出 PUBLISH_STOPPED）", async () => {
    const ctx = makeContext();
    mocks.pullLatestCode.mockImplementationOnce(async () => {
      ctx.signal.stopped = true;
      return { code: 0, msg: "ok", data: { skipped: false } };
    });

    await expect(oneClickPublishing(ctx)).rejects.toThrow("PUBLISH_STOPPED");
  });
});

describe("getServerDetail", () => {
  it.each([
    [{}, "空对象"],
    [null, "null"],
    [undefined, "undefined"],
    [{ id: 2 }, "不匹配 ID"],
  ])("code 为 0 但返回%s时拒绝结果", async (server, _label) => {
    const ctx = makeContext();
    mocks.getServerById.mockResolvedValue({ code: 0, msg: "", data: { data: server } });

    await expect(getServerDetail(ctx, 1)).resolves.toBeNull();
  });

  it("code 非零时保留错误日志并返回 null", async () => {
    const ctx = makeContext();
    mocks.getServerById.mockResolvedValue({ code: -1, msg: "查询失败", data: { data: {} } });

    await expect(getServerDetail(ctx, 1)).resolves.toBeNull();
    expect(ctx.logger.print).toHaveBeenCalledWith("查询失败", "log-error");
  });
});

describe("发布前定向备份", () => {
  it("只生成 WpfClient 备份时跳过损坏的其他服务配置，并按旧字段目标生成路径", async () => {
    const { loadBackupItems: loadActualBackupItems } = await vi.importActual<typeof import("@/utils/backupAppconfig")>("@/utils/backupAppconfig");
    const ctx = makeContext();
    ctx.appconfig.configItems.webApiHost.serverArr = null;
    ctx.appconfig.configItems.wpfClient = {
      clientPath: "D:/wpf",
      generateDirJson: '["Plugins"]',
      serverId: 9,
      serverName: "旧字段服务器",
      serverPath: "D:/wpf-live/",
      serverArr: [{ id: 88, name: "过期数组服务器", serverPathArr: [{ label: "", value: [{ identity: "wrong", path: "D:/wrong" }] }] }],
    };
    const targets = [{ key: "wpfClient", id: 9, name: "旧字段服务器", paths: ["D:/wpf-live"] }];
    const snapshotBefore = JSON.stringify(ctx.appconfig);

    const result = await loadActualBackupItems(ctx.appconfig.id, "发布前备份", false, { snapshot: ctx.appconfig, targets } as any);

    expect(result).not.toBe(false);
    expect((result as any).backupItems.webApiHost).toEqual([]);
    expect((result as any).backupItems.wpfClient).toMatchObject([
      { serverId: 9, serverName: "旧字段服务器", backupPaths: [{ publishPath: "D:/wpf-live" }] },
    ]);
    expect(mocks.cmdInvoke.mock.calls.some(([name, args]) => name === "read_all_dlls" && args?.dir === "D:/api")).toBe(false);
    expect(JSON.stringify(ctx.appconfig)).toBe(snapshotBefore);
  });

  it("两服务发布时仅生成并保留两个参与服务的备份项", async () => {
    const { loadBackupItems: loadActualBackupItems } = await vi.importActual<typeof import("@/utils/backupAppconfig")>("@/utils/backupAppconfig");
    const ctx = makeContext();
    ctx.appconfig.configItems.wpfClient = {
      clientPath: "D:/wpf",
      generateDirJson: '["Plugins"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/wpf-live",
      serverArr: [],
    };
    ctx.appconfig.configItems.webApiHost.serverArr = [
      { id: 1, name: "Api服务器", serverPathArr: [{ label: "", value: [{ identity: "Api", path: "D:/api-live" }] }] },
    ];
    const targets = [
      { key: "webApiHost", id: 1, name: "Api服务器", paths: ["D:/api-live"] },
      { key: "wpfClient", id: 9, name: "Wpf服务器", paths: ["D:/wpf-live"] },
    ];

    const result = await loadActualBackupItems(ctx.appconfig.id, "发布前备份", false, { snapshot: ctx.appconfig, targets } as any);

    expect((result as any).backupItems.webApiHost).toMatchObject([
      { serverId: 1, backupPaths: [{ publishPath: "D:/api-live" }] },
    ]);
    expect((result as any).backupItems.wpfClient).toMatchObject([
      { serverId: 9, backupPaths: [{ publishPath: "D:/wpf-live" }] },
    ]);
    expect((result as any).backupItems.webClient).toEqual([]);
    expect((result as any).backupItems.scheduleServer).toEqual([]);
    expect((result as any).backupItems.spcMonitor).toEqual([]);
  });

  it("只把目标备份传给远程备份并将筛选后的 JSON 落库", async () => {
    const ctx = makeContext();
    const target = { key: "wpfClient", id: 9, name: "Wpf服务器", paths: ["D:/wpf-live"] };
    const wpfBackup = {
      serverId: 9,
      serverName: "Wpf服务器",
      backupPaths: [{ identity: "WpfClient", publishPath: "D:/wpf-live", backupPath: "D:/backup/wpf", backFiles: ["Plugins.zip"] }],
    };
    const backupData = {
      id: 0,
      projectId: 1,
      projectName: "测试项目",
      environment: 1,
      backupDate: "2026-09-22",
      remark: "发布前备份",
      backupItemsJson: "",
      backupItems: { dllMode: null, dllModeValue: null, webApiHost: null, scheduleServer: null, webClient: null, wpfClient: [wpfBackup], spcMonitor: null, isNewVersion: false },
    };
    backupData.backupItemsJson = JSON.stringify(backupData.backupItems);
    mocks.loadBackupItems.mockResolvedValue(backupData);

    await expect(publishBeforeBackup(ctx, [target] as any)).resolves.toBe(true);

    expect(mocks.loadBackupItems).toHaveBeenCalledWith(ctx.appconfig.id, "发布前备份", false, {
      snapshot: ctx.appconfig,
      targets: [target],
    });
    expect(mocks.backupRemoteServer).toHaveBeenCalledTimes(1);
    expect(mocks.backupRemoteServer.mock.calls[0][0]).toBe("WpfClient");
    expect(mocks.backupRemoteServer.mock.calls[0][1]).toEqual([wpfBackup]);
    expect(mocks.insertBackup).toHaveBeenCalledTimes(1);
    expect(JSON.parse(mocks.insertBackup.mock.calls[0][0].backupItemsJson)).toMatchObject({
      webApiHost: null,
      scheduleServer: null,
      webClient: null,
      wpfClient: [wpfBackup],
      spcMonitor: null,
    });
  });

  it("目标路径没有备份项时在任何远程备份前阻断", async () => {
    const ctx = makeContext();
    mocks.loadBackupItems.mockResolvedValue({
      backupItems: { dllMode: null, dllModeValue: null, webApiHost: null, scheduleServer: null, webClient: null, wpfClient: [], spcMonitor: null, isNewVersion: false },
      backupItemsJson: "{}",
    });

    await expect(publishBeforeBackup(ctx, [{ key: "wpfClient", id: 9, name: "Wpf服务器", paths: ["D:/wpf-live"] }] as any)).resolves.toBe(false);

    expect(mocks.backupRemoteServer).not.toHaveBeenCalled();
    expect(mocks.insertBackup).not.toHaveBeenCalled();
    expect(ctx.logger.print).toHaveBeenCalledWith(expect.stringContaining("D:/wpf-live"), "log-error");
  });

  it("远程备份返回跳过文件清单时以警告日志输出明细", async () => {
    const ctx = makeContext();
    const target = { key: "wpfClient", id: 9, name: "Wpf服务器", paths: ["D:/wpf-live"] };
    const wpfBackup = {
      serverId: 9,
      serverName: "Wpf服务器",
      backupPaths: [{ identity: "WpfClient", publishPath: "D:/wpf-live", backupPath: "D:/backup/wpf", backFiles: ["NewFeature.dll"] }],
    };
    const backupData = {
      id: 0,
      projectId: 1,
      projectName: "测试项目",
      environment: 1,
      backupDate: "2026-09-22",
      remark: "发布前备份",
      backupItemsJson: "",
      backupItems: { dllMode: null, dllModeValue: null, webApiHost: null, scheduleServer: null, webClient: null, wpfClient: [wpfBackup], spcMonitor: null, isNewVersion: false },
    };
    backupData.backupItemsJson = JSON.stringify(backupData.backupItems);
    mocks.loadBackupItems.mockResolvedValue(backupData);
    mocks.backupRemoteServer.mockResolvedValue({
      code: 0,
      msg: "服务[WpfClient]备份成功！（跳过 1 个远程不存在的文件）",
      data: ["NewFeature.dll"],
    });

    await expect(publishBeforeBackup(ctx, [target] as any)).resolves.toBe(true);

    expect(ctx.logger.print).toHaveBeenCalledWith("跳过 1 个远程不存在的文件：", "log-warning");
    expect(ctx.logger.print).toHaveBeenCalledWith("　　- NewFeature.dll", "log-warning");
  });

  it("成功写入备份后会关联 deployRecorder 的 backupId", async () => {
    const setBackupId = vi.fn().mockResolvedValue(undefined);
    const ctx = makeContext({ deployRecorder: { step: vi.fn(), done: vi.fn(), finish: vi.fn(), setBackupId } });
    const target = { key: "wpfClient", id: 9, name: "Wpf服务器", paths: ["D:/wpf-live"] };
    const wpfBackup = {
      serverId: 9,
      serverName: "Wpf服务器",
      backupPaths: [{ identity: "WpfClient", publishPath: "D:/wpf-live", backupPath: "D:/backup/wpf", backFiles: ["Plugins.zip"] }],
    };
    const backupData = {
      id: 0,
      projectId: 1,
      projectName: "测试项目",
      environment: 1,
      backupDate: "2026-09-22",
      remark: "发布前备份",
      backupItemsJson: "",
      backupItems: { dllMode: null, dllModeValue: null, webApiHost: null, scheduleServer: null, webClient: null, wpfClient: [wpfBackup], spcMonitor: null, isNewVersion: false },
    };
    backupData.backupItemsJson = JSON.stringify(backupData.backupItems);
    mocks.loadBackupItems.mockResolvedValue(backupData);

    await expect(publishBeforeBackup(ctx, [target] as any)).resolves.toBe(true);

    expect(setBackupId).toHaveBeenCalledTimes(1);
    expect(setBackupId).toHaveBeenCalledWith(101);
  });

  it("备份项包含同 serverId 的多条拆分记录时，门禁聚合全部 backupPaths 校验不误判缺失", async () => {
    const ctx = makeContext();
    const splitBackups = [
      {
        serverId: 1,
        serverName: "中恒-正式",
        backupPaths: [{ identity: "s8031", publishPath: "D:/SMOM8.3/Publish/WebApiHost8031", backupPath: "D:/bk/8031", backFiles: ["A.dll"] }],
      },
      {
        serverId: 1,
        serverName: "中恒-正式",
        backupPaths: [{ identity: "s8032", publishPath: "D:/SMOM8.3/Publish/WebApiHost8032", backupPath: "D:/bk/8032", backFiles: ["A.dll"] }],
      },
      {
        serverId: 1,
        serverName: "中恒-正式",
        backupPaths: [{ identity: "s8035", publishPath: "D:/SMOM8.3/Publish/WebApiHost8035_看板", backupPath: "D:/bk/8035", backFiles: ["A.dll"] }],
      },
    ];
    mocks.loadBackupItems.mockResolvedValueOnce({
      id: 0,
      projectId: 1,
      projectName: "中恒-正式",
      environment: 3,
      backupDate: "2026-12-02 21:35:29",
      remark: "发布前备份",
      backupItemsJson: JSON.stringify({ webApiHost: splitBackups }),
      backupItems: { dllMode: null, dllModeValue: null, webApiHost: splitBackups, scheduleServer: null, webClient: null, wpfClient: null, spcMonitor: null, isNewVersion: false },
    });

    const targets = [
      {
        key: "webApiHost",
        id: 1,
        name: "中恒-正式",
        paths: [
          "D:/SMOM8.3/Publish/WebApiHost8031",
          "D:/SMOM8.3/Publish/WebApiHost8032",
          "D:/SMOM8.3/Publish/WebApiHost8035_看板",
        ],
      },
    ];

    await expect(publishBeforeBackup(ctx, targets as any)).resolves.toBe(true);
    expect(mocks.backupRemoteServer).toHaveBeenCalledTimes(1);
    expect(mocks.backupRemoteServer.mock.calls[0][0]).toBe("WebApiHost");
    const passedPaths = (mocks.backupRemoteServer.mock.calls[0][1] as any[])
      .flatMap((s) => s.backupPaths.map((p: any) => p.publishPath));
    expect(passedPaths).toEqual([
      "D:/SMOM8.3/Publish/WebApiHost8031",
      "D:/SMOM8.3/Publish/WebApiHost8032",
      "D:/SMOM8.3/Publish/WebApiHost8035_看板",
    ]);
  });

  it("存量重复 serverArr 经真实 loadBackupItems + publishBeforeBackup 端到端通过", async () => {
    const { loadBackupItems: loadActualBackupItems } = await vi.importActual<typeof import("@/utils/backupAppconfig")>("@/utils/backupAppconfig");
    const ctx = makeContext();
    ctx.appconfig.configItems.webApiHost = {
      clientPath: "D:/api",
      serverIds: [1, 1, 1],
      serverArr: [
        { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8031", path: "D:/SMOM8.3/Publish/WebApiHost8031" }] }] },
        { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8032", path: "D:/SMOM8.3/Publish/WebApiHost8032" }] }] },
        { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8035", path: "D:/SMOM8.3/Publish/WebApiHost8035_看板" }] }] },
      ],
    };
    const targets = [
      {
        key: "webApiHost",
        id: 1,
        name: "中恒-正式",
        paths: [
          "D:/SMOM8.3/Publish/WebApiHost8031",
          "D:/SMOM8.3/Publish/WebApiHost8032",
          "D:/SMOM8.3/Publish/WebApiHost8035_看板",
        ],
      },
    ];
    mocks.loadBackupItems.mockImplementationOnce((...args: any[]) => (loadActualBackupItems as any)(...args));

    await expect(publishBeforeBackup(ctx, targets as any)).resolves.toBe(true);
    expect(mocks.backupRemoteServer).toHaveBeenCalledTimes(1);
    const passedPaths = (mocks.backupRemoteServer.mock.calls[0][1] as any[])
      .flatMap((s) => s.backupPaths.map((p: any) => p.publishPath));
    expect(passedPaths).toEqual([
      "D:/SMOM8.3/Publish/WebApiHost8031",
      "D:/SMOM8.3/Publish/WebApiHost8032",
      "D:/SMOM8.3/Publish/WebApiHost8035_看板",
    ]);
  });
});

describe("WpfClient 发布文件清单", () => {
  it("递归获取 Domain/UI 文件并从程序集数和时间范围排除根级 ZIP", async () => {
    const ctx = makeContext();
    ctx.status.map = { webApiHost: "removed", scheduleServer: "removed", webClient: "removed", wpfClient: "pending", spcMonitor: "removed" };
    Object.assign(ctx.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
    });
    const files = Array.from({ length: 10 }, (_, index) => ({
      name: `Domain/SIE.Domain${index}.dll`,
      modifiedTime: index === 0 ? "2026-09-22 09:00:00" : "2026-09-22 09:30:00",
      size: 100,
    }));
    files.push({ name: "UI/SIE.Wpf.UI.dll", modifiedTime: "2026-09-22 10:00:00", size: 200 });
    files.push({ name: "Plugins.zip", modifiedTime: "1900-01-01 00:00:00", size: 300 });
    mocks.cmdInvoke.mockImplementation(async (name: string) => name === "list_files_with_meta"
      ? { code: 0, msg: "", data: files }
      : { code: 0, msg: "", data: [] });

    const summary = await collectServiceFileSummary(ctx);

    expect(summary.items).toHaveLength(1);
    expect(summary.items[0]).toMatchObject({
      service: "WpfClient",
      count: 11,
      timeRange: "2026-09-22 09:00:00 ~ 2026-09-22 10:00:00",
    });
    expect(summary.items[0].files).toHaveLength(11);
    expect(summary.items[0].files.some((file) => file.name === "Plugins.zip")).toBe(false);
    expect(mocks.cmdInvoke).toHaveBeenCalledWith("list_files_with_meta", {
      path: "D:/out/WpfClient",
      recursive: true,
    });
  });

  it("其他服务仍使用平铺枚举", async () => {
    const ctx = makeContext();
    ctx.status.map = { webApiHost: "pending", scheduleServer: "removed", webClient: "removed", wpfClient: "removed", spcMonitor: "removed" };
    mocks.cmdInvoke.mockImplementation(async (name: string) => name === "list_files_with_meta"
      ? { code: 0, msg: "", data: [{ name: "Api.dll", modifiedTime: "2026-09-22 09:00:00", size: 10 }] }
      : { code: 0, msg: "", data: [] });

    const summary = await collectServiceFileSummary(ctx);

    expect(summary.items[0].count).toBe(1);
    expect(mocks.cmdInvoke).toHaveBeenCalledWith("list_files_with_meta", {
      path: "D:/out/WebApiHost",
      recursive: false,
    });
  });

  it.each([false, true])("WpfClient 扫描失败时记录目录并阻断发布（isScheduled=%s）", async (isScheduled) => {
    const confirmBeforeUpload = vi.fn().mockResolvedValue(false);
    const ctx = makeContext({ isScheduled, confirmBeforeUpload });
    ctx.status.map = { webApiHost: "removed", scheduleServer: "removed", webClient: "removed", wpfClient: "pending", spcMonitor: "removed" };
    Object.assign(ctx.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/wpf-live",
    });
    ctx.appconfig.configItems.isBackup = 0;
    mocks.cmdInvoke.mockImplementation(async (name: string) => name === "list_files_with_meta"
      ? { code: 1, msg: "", data: "access denied" }
      : { code: 0, msg: "", data: [] });

    await expect(projectPublish(ctx)).resolves.toBe(false);

    expect(ctx.logger.print).toHaveBeenCalledWith(
      expect.stringContaining("D:/out/WpfClient"),
      "log-error"
    );
    expect(mocks.loadBackupItems).not.toHaveBeenCalled();
    expect(confirmBeforeUpload).not.toHaveBeenCalled();
  });

  it("WpfClient 空输出：仅 WpfClient active 时定时链路全空中止；WpfClient + 其它服务有命中时手动链路按服务跳过", async () => {
    const scheduled = makeContext({ isScheduled: true });
    scheduled.status.map = { webApiHost: "removed", scheduleServer: "removed", webClient: "removed", wpfClient: "pending", spcMonitor: "removed" };
    Object.assign(scheduled.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/wpf-live",
    });
    scheduled.appconfig.configItems.isBackup = 0;
    mocks.cmdInvoke.mockImplementation(async (name: string) =>
      name === "list_files_with_meta" ? { code: 0, msg: "", data: [] } : { code: 0, msg: "", data: [] });

    await expect(projectPublish(scheduled)).resolves.toBe(false);
    expect(scheduled.logger.print).toHaveBeenCalledWith(
      expect.stringContaining("DLL 范围内未命中任何文件"),
      "log-error"
    );
    expect(scheduled.status.map.wpfClient).toBe("pending");

    const confirmBeforeUpload = vi.fn().mockResolvedValue(true);
    const manual = makeContext({ confirmBeforeUpload });
    manual.status.map = { webApiHost: "pending", scheduleServer: "removed", webClient: "removed", wpfClient: "pending", spcMonitor: "removed" };
    Object.assign(manual.appconfig.configItems.webApiHost, { clientPath: "D:/api" });
    Object.assign(manual.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/wpf-live",
    });
    manual.appconfig.configItems.isBackup = 0;
    const filesByPath: Record<string, any[]> = {
      "D:/out/WebApiHost": [{ name: "Api.dll", modifiedTime: "2026-09-22 09:00:00", size: 10 }],
    };
    mocks.cmdInvoke.mockImplementation(async (name: string, args: any) =>
      name === "list_files_with_meta"
        ? { code: 0, msg: "", data: filesByPath[args.path] ?? [] }
        : { code: 0, msg: "", data: [] });

    await expect(projectPublish(manual)).resolves.toBe(true);
    expect(manual.logger.print).toHaveBeenCalledWith(
      expect.stringContaining("跳过发布（不停服务、不上传）"),
      "log-warning"
    );
    expect(manual.status.map.wpfClient).toBe("published");
    expect(manual.status.map.webApiHost).toBe("published");
  });

  it("部分服务零命中时自动跳过，摘要按实际口径统计", async () => {
    const ctx = makeContext();
    ctx.status.map = { webApiHost: "pending", scheduleServer: "removed", webClient: "pending", wpfClient: "removed", spcMonitor: "removed" };
    Object.assign(ctx.appconfig.configItems.webApiHost, { clientPath: "D:/api" });
    Object.assign(ctx.appconfig.configItems.webClient, { clientPath: "D:/web" });
    ctx.appconfig.configItems.isBackup = 0;
    const filesByPath: Record<string, any[]> = {
      "D:/out/WebApiHost": [],
      "D:/out/WebClient": [{ name: "Web.js", modifiedTime: "2026-09-22 09:00:00", size: 10 }],
    };
    mocks.cmdInvoke.mockImplementation(async (name: string, args: any) =>
      name === "list_files_with_meta"
        ? { code: 0, msg: "", data: filesByPath[args.path] ?? [] }
        : { code: 0, msg: "", data: [] });

    await expect(projectPublish(ctx)).resolves.toBe(true);

    expect(ctx.logger.print).toHaveBeenCalledWith(
      expect.stringContaining("服务 WebApiHost 在 DLL 范围内未命中任何文件"),
      "log-warning"
    );
    expect(ctx.logger.print).toHaveBeenCalledWith(
      expect.stringContaining("成功 1 个服务（跳过 4 个：ScheduleServer、SpcMonitor、WpfClient、WebApiHost）"),
      "log-success"
    );
    expect(ctx.status.map.webApiHost).toBe("published");
  });

  it("全部服务零命中时中止发布且不标记任何服务", async () => {
    const ctx = makeContext();
    ctx.status.map = { webApiHost: "pending", scheduleServer: "removed", webClient: "removed", wpfClient: "removed", spcMonitor: "removed" };
    Object.assign(ctx.appconfig.configItems.webApiHost, { clientPath: "D:/api" });
    ctx.appconfig.configItems.isBackup = 0;
    mocks.cmdInvoke.mockImplementation(async (name: string) =>
      name === "list_files_with_meta" ? { code: 0, msg: "", data: [] } : { code: 0, msg: "", data: [] });

    await expect(projectPublish(ctx)).resolves.toBe(false);
    expect(ctx.logger.print).toHaveBeenCalledWith(
      expect.stringContaining("DLL 范围内未命中任何文件"),
      "log-error"
    );
    expect(ctx.status.map.webApiHost).toBe("pending");
  });
});

describe("WpfClient 批次归档和安全提交接入", () => {
  it("旧版下载旧包后先归档，再构造候选；提交失败时保留 previous/candidate", async () => {
    const ctx = makeContext();
    const events: string[] = [];
    Object.assign(ctx.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/remote",
      isCompress: 1,
      compressFileJson: '["Plugins.zip"]',
    });
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      events.push(name);
      if (name === "exists") return { code: 0, msg: "", data: true };
      return { code: 0, msg: "", data: [] };
    });
    mocks.prepareWpfReleaseArchive.mockImplementation(async (_ctx: any, _serverId: number, _temp: string, _remote: string, zipNames: string[]) => {
      events.push("prepare-previous");
      expect(zipNames).toEqual(["Plugins.zip"]);
      return {
        runId: "run_test",
        projectName: "测试项目",
        environment: 1,
        serverId: 9,
        remotePath: "D:/remote",
        archiveDir: "D:/out/release-archive/WpfClient/9/run_test",
        status: "inProgress",
        pinned: false,
        files: [{ path: "previous/Plugins.zip", fileName: "Plugins.zip", role: "previous", remotePath: "D:/remote/Plugins.zip", sha256: "old-hash", size: 12 }],
        recoveryPaths: [],
        updatedAt: 0,
        finishedAt: null,
      };
    });
    mocks.wpfArchiveFile.mockImplementation(async (args: any) => {
      events.push(`archive-${args.role}-${args.fileName}`);
      return { code: 0, msg: "", data: { path: `${args.archiveRoot}/${args.role}/${args.fileName}`, fileName: args.fileName, role: args.role, remotePath: args.remotePath, sha256: `${args.role}-hash`, size: 12 } };
    });
    mocks.commitWpfRelease.mockImplementation(async () => {
      events.push("commit");
      return { status: "unchanged", message: "暂存文件校验失败", lockPath: "", livePaths: [], stagedPaths: [], rollbackPaths: [], failedPaths: [], recoveryPaths: [], warnings: [] };
    });

    await expect(publishWpfClient(ctx)).resolves.toBe(false);

    expect(events.indexOf("download_server_files")).toBeLessThan(events.indexOf("prepare-previous"));
    expect(events.indexOf("prepare-previous")).toBeLessThan(events.indexOf("un_zip"));
    expect(mocks.wpfArchiveFile.mock.calls.map(([args]) => [args.role, args.fileName])).toContainEqual(["candidate", "Plugins.zip"]);
    expect(mocks.wpfArchiveFile.mock.calls.map(([args]) => [args.role, args.fileName])).toContainEqual(["candidate", "Manifest.xml"]);
    expect(mocks.cmdInvoke).toHaveBeenCalledWith("copy_path", expect.objectContaining({ source: "D:/out/WpfClient/Domain" }));
    expect(mocks.cmdInvoke).toHaveBeenCalledWith("copy_path", expect.objectContaining({ source: "D:/out/WpfClient/UI" }));
    expect(mocks.cmdInvoke).not.toHaveBeenCalledWith("delete_paths", { paths: ["D:/out/WpfClient/tempPublish/merged/Plugins/Domain"] });
    expect(mocks.uploadServerFilesWithRetry).not.toHaveBeenCalled();
  });

  it("旧版 Plugins 候选只叠加筛选输出并保留未选中的旧 DLL", async () => {
    const ctx = makeContext();
    const virtualFiles = new Map<string, string>();
    const directories = new Set<string>();
    const zipEntries = new Map<string, Map<string, string>>();
    Object.assign(ctx.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/remote",
      isCompress: 1,
      compressFileJson: '["Plugins.zip"]',
    });
    for (let index = 0; index < 30; index++) {
      virtualFiles.set(`D:/wpf/Domain/Raw${index}.dll`, `raw-${index}`);
    }
    for (let index = 0; index < 20; index++) {
      virtualFiles.set(`D:/out/WpfClient/previous/Plugins/Domain/D${String(index).padStart(2, "0")}.dll`, `old-${index}`);
    }
    virtualFiles.set("D:/out/WpfClient/previous/Plugins/UI/SIE.Wpf.UI.dll", "old-ui");
    for (let index = 0; index < 10; index++) {
      virtualFiles.set(`D:/out/WpfClient/Domain/D${String(index).padStart(2, "0")}.dll`, `selected-${index}`);
    }
    virtualFiles.set("D:/out/WpfClient/UI/SIE.Wpf.UI.dll", "selected-ui");

    const under = (filePath: string, directory: string) => filePath.startsWith(`${directory}/`);
    mocks.cmdInvoke.mockImplementation(async (name: string, args: any) => {
      if (name === "exists") {
        const found = directories.has(args.path) || [...virtualFiles.keys()].some((filePath) => under(filePath, args.path));
        return found ? { code: 0, msg: "", data: true } : { code: -1, msg: "missing", data: false };
      }
      if (name === "create_dir") {
        directories.add(args.path);
        return { code: 0, msg: "", data: true };
      }
      if (name === "delete_paths") {
        for (const target of args.paths as string[]) {
          for (const filePath of [...virtualFiles.keys()]) if (under(filePath, target)) virtualFiles.delete(filePath);
          for (const directory of [...directories]) if (directory === target || under(directory, target)) directories.delete(directory);
        }
        return { code: 0, msg: "", data: true };
      }
      if (name === "un_zip") {
        const destination = args.destination as string;
        directories.add(destination);
        for (let index = 0; index < 20; index++) {
          virtualFiles.set(`${destination}/Domain/D${String(index).padStart(2, "0")}.dll`, `old-${index}`);
        }
        virtualFiles.set(`${destination}/UI/SIE.Wpf.UI.dll`, "old-ui");
        return { code: 0, msg: "", data: true };
      }
      if (name === "copy_path") {
        const source = args.source as string;
        const destination = args.destination as string;
        directories.add(destination);
        for (const [filePath, content] of [...virtualFiles.entries()]) {
          if (under(filePath, source)) {
            virtualFiles.set(`${destination}/${filePath.slice(source.length + 1)}`, content);
          }
        }
        return { code: 0, msg: "", data: true };
      }
      if (name === "compress_zip") {
        const entries = new Map<string, string>();
        for (const directory of args.filePaths as string[]) {
          const prefix = directory.substring(directory.lastIndexOf("/") + 1);
          for (const [filePath, content] of virtualFiles) {
            if (under(filePath, directory)) entries.set(`${prefix}/${filePath.slice(directory.length + 1)}`, content);
          }
        }
        zipEntries.set(args.dstFile, entries);
        virtualFiles.set(args.dstFile, "candidate zip");
        return { code: 0, msg: "", data: true };
      }
      return { code: 0, msg: "", data: [] };
    });
    mocks.wpfArchiveFile.mockImplementation(async (args: any) => {
      if (args.role === "candidate" && args.fileName === "Plugins.zip") {
        const entries = zipEntries.get(args.sourcePath)!;
        expect(entries.size).toBe(21);
        expect(entries.get("Domain/D00.dll")).toBe("selected-0");
        expect(entries.get("Domain/D19.dll")).toBe("old-19");
        expect(entries.get("UI/SIE.Wpf.UI.dll")).toBe("selected-ui");
      }
      return { code: 0, msg: "", data: { path: args.sourcePath, fileName: args.fileName, role: args.role, remotePath: args.remotePath, sha256: "hash", size: 1 } };
    });

    await expect(publishWpfClient(ctx)).resolves.toBe(true);

    expect(mocks.cmdInvoke).not.toHaveBeenCalledWith("copy_path", expect.objectContaining({ source: "D:/wpf/Domain" }));
    expect(mocks.uploadServerFilesWithRetry).not.toHaveBeenCalled();
  });

  it("Manifest 版本升级失败时不提交 ZIP 或 Manifest", async () => {
    const ctx = makeContext();
    Object.assign(ctx.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/remote",
      isCompress: 1,
      compressFileJson: '["Plugins.zip"]',
    });
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      if (name === "upgrade_module_version") return { code: 1, msg: "", data: "manifest update failed" };
      if (name === "exists") return { code: 0, msg: "", data: true };
      return { code: 0, msg: "", data: [] };
    });

    await expect(publishWpfClient(ctx)).resolves.toBe(false);

    expect(mocks.uploadServerFilesWithRetry).not.toHaveBeenCalled();
    expect(mocks.commitWpfRelease).not.toHaveBeenCalled();
  });

  it("旧版和新版 WpfClient 都经过同一个提交函数", async () => {
    const oldContext = makeContext();
    Object.assign(oldContext.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf",
      generateDirJson: '["Domain","UI"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/remote",
      isCompress: 1,
      compressFileJson: '["Plugins.zip"]',
    });
    const newContext = makeContext();
    newContext.appconfig.configItems.isNewVersion = true;
    Object.assign(newContext.appconfig.configItems.wpfClient, {
      clientPath: "D:/wpf-new",
      generateDirJson: '["Plugins"]',
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/remote",
      isCompress: 1,
      compressFileJson: '["Plugins.zip"]',
    });
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      if (name === "exists") return { code: 0, msg: "", data: true };
      return { code: 0, msg: "", data: [] };
    });

    await expect(publishWpfClient(oldContext)).resolves.toBe(true);
    await expect(newPublishWpfClient(newContext)).resolves.toBe(true);

    expect(mocks.prepareWpfReleaseArchive).toHaveBeenCalledTimes(2);
    expect(mocks.commitWpfRelease).toHaveBeenCalledTimes(2);
    expect(mocks.cmdInvoke).toHaveBeenCalledWith("copy_path", expect.objectContaining({ source: "D:/out/WpfClient/Plugins" }));
    expect(mocks.cmdInvoke).not.toHaveBeenCalledWith("copy_path", expect.objectContaining({ source: "D:/wpf-new/Plugins" }));
    expect(mocks.uploadServerFilesWithRetry).not.toHaveBeenCalled();
  });

  it("准备归档时先留存 Manifest 和所有旧 ZIP，并把批次绑定到远程目录", async () => {
    const { prepareWpfReleaseArchive: prepareActual } = await vi.importActual<typeof import("@/utils/wpfReleaseArtifacts")>("@/utils/wpfReleaseArtifacts");
    const ctx = makeContext({ deployRecorder: { runId: "run_prepare" } });
    const archived: any[] = [];
    let listCalls = 0;
    mocks.cmdInvoke.mockImplementation(async (name: string, args: any) => {
      if (name === "wpf_list_archive_runs") {
        listCalls++;
        if (listCalls === 1) return { code: 0, msg: "", data: [] };
        return {
          code: 0,
          msg: "",
          data: [{
            runId: "run_prepare",
            projectName: ctx.projectName,
            environment: ctx.environment,
            serverId: 9,
            remotePath: "/srv/wpf",
            archiveDir: "D:/out/release-archive/WpfClient/9/run_prepare",
            status: "inProgress",
            pinned: false,
            files: archived,
            recoveryPaths: [],
            updatedAt: 1,
            finishedAt: null,
          }],
        };
      }
      if (name === "wpf_archive_file") {
        const item = { ...args, path: `${args.archiveRoot}/9/${args.runId}/${args.role}/${args.fileName}`, sha256: `hash-${args.fileName}`, size: 12 };
        archived.push(item);
        return { code: 0, msg: "", data: item };
      }
      if (name === "wpf_prune_archive") return { code: 0, msg: "", data: { removedRuns: [], warnings: [] } };
      return { code: 0, msg: "", data: [] };
    });

    const runInfo = await prepareActual(ctx, 9, "D:/out/WpfClient/tempPublish", "/srv/wpf", ["Plugins.zip", "Lib.zip"]);

    expect(archived.map((file) => [file.role, file.fileName, file.remotePath])).toEqual([
      ["previous", "Manifest.xml", "/srv/wpf/Manifest.xml"],
      ["previous", "Plugins.zip", "/srv/wpf/Plugins.zip"],
      ["previous", "Lib.zip", "/srv/wpf/Lib.zip"],
    ]);
    expect(runInfo.remotePath).toBe("/srv/wpf");
    expect(runInfo.files).toHaveLength(3);
  });

  it("提交时只上传归档候选到 uploading 路径，并用旧包哈希调用验证切换", async () => {
    const { commitWpfRelease: commitActual } = await vi.importActual<typeof import("@/utils/wpfReleaseArtifacts")>("@/utils/wpfReleaseArtifacts");
    const ctx = makeContext();
    const file = (role: "previous" | "candidate", fileName: string, sha256: string) => ({
      path: `D:/out/release-archive/WpfClient/9/run_commit/${role}/${fileName}`,
      fileName,
      role,
      remotePath: `/srv/wpf/${fileName}`,
      sha256,
      size: 12,
    });
    const runInfo = {
      runId: "run_commit",
      projectName: ctx.projectName,
      environment: ctx.environment,
      serverId: 9,
      remotePath: "/srv/wpf",
      archiveDir: "D:/out/release-archive/WpfClient/9/run_commit",
      status: "inProgress",
      pinned: false,
      files: [
        file("previous", "Plugins.zip", "previous-zip"),
        file("previous", "Manifest.xml", "previous-manifest"),
        file("candidate", "Plugins.zip", "candidate-zip"),
        file("candidate", "Manifest.xml", "candidate-manifest"),
      ],
      recoveryPaths: [],
      updatedAt: 1,
      finishedAt: null,
    };
    mocks.uploadServerFilesWithRetry.mockResolvedValue({ code: 0, msg: "", data: true });
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      if (name === "wpf_list_archive_runs") return { code: 0, msg: "", data: [runInfo] };
      if (name === "wpf_verify_promote") return {
        code: 0,
        msg: "",
        data: { status: "success", message: "ok", lockPath: "/srv/wpf/.wpf-release.lock", livePaths: [], stagedPaths: [], rollbackPaths: [], failedPaths: [], recoveryPaths: [], warnings: [] },
      };
      if (name === "wpf_finish_archive_run") return { code: 0, msg: "", data: { ...runInfo, status: "success" } };
      if (name === "wpf_prune_archive") return { code: 0, msg: "", data: { removedRuns: [], warnings: [] } };
      return { code: 0, msg: "", data: [] };
    });

    const result = await commitActual(ctx, runInfo as any, { server: "srv:22", username: "user", password: "secret" });

    expect(result.status).toBe("success");
    expect(mocks.uploadServerFilesWithRetry).toHaveBeenCalledTimes(2);
    expect(mocks.uploadServerFilesWithRetry.mock.calls.map(([args]) => args.remotePaths[0])).toEqual([
      "/srv/wpf/Plugins.zip.uploading.run_commit",
      "/srv/wpf/Manifest.xml.uploading.run_commit",
    ]);
    const promoteCall = mocks.cmdInvoke.mock.calls.find(([name]) => name === "wpf_verify_promote")!;
    expect(promoteCall[1].files).toEqual([
      { stagedPath: "/srv/wpf/Plugins.zip.uploading.run_commit", remotePath: "/srv/wpf/Plugins.zip", sha256: "candidate-zip", previousSha256: "previous-zip", isManifest: false },
      { stagedPath: "/srv/wpf/Manifest.xml.uploading.run_commit", remotePath: "/srv/wpf/Manifest.xml", sha256: "candidate-manifest", previousSha256: "previous-manifest", isManifest: true },
    ]);
    expect(mocks.cmdInvoke).toHaveBeenCalledWith("wpf_finish_archive_run", expect.objectContaining({ status: "success" }));
  });
});

describe("服务目录增量同步上传", () => {
  const dockerServer = {
    id: 1,
    projectId: 1,
    projectName: "测试项目",
    name: "Api服务器",
    os: 2,
    ip: "127.0.0.1",
    port: 22,
    account: "root",
    pwd: "pwd",
    description: null,
  };
  const serverPathArr = [
    {
      label: "",
      value: [{ identity: "webapi", path: "/srv/api" }],
    },
  ];

  it("差异上传开启时传 force=false 并输出跳过数与耗时日志", async () => {
    const currLog = { content: { uploadFile: {} as Record<string, unknown> } };
    const print = vi.fn(() => currLog);
    const ctx = makeContext({
      logger: { print, clear: vi.fn(), logs: { value: [] } },
    });
    mocks.isIncrementalUploadEnabled.mockReturnValue(true);
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      if (name === "read_files") return { code: 0, msg: "", data: ["a.dll", "b.dll"] };
      return { code: 0, msg: "", data: "" };
    });
    mocks.syncDirWithRetry.mockImplementation(async (_args: any, options: any) => {
      options.onProgress?.({
        tabId: "sync_1",
        current: 1,
        total: 2,
        uploaded: 0,
        skipped: 1,
        fileName: "a.dll",
      });
      expect(currLog.content.uploadFile).toEqual({
        prefix: "已处理（已跳过 1 个）：",
        currNumber: 1,
        totalNumber: 2,
      });
      return {
        code: 0,
        msg: "",
        data: { total: 2, uploaded: 1, skipped: 1, bytes: 100, scanMs: 5, transferMs: 10 },
      };
    });

    await expect(serverPublish(ctx, dockerServer, serverPathArr, "WebApiHost")).resolves.toBe(true);

    expect(mocks.syncDirWithRetry).toHaveBeenCalledTimes(1);
    expect(mocks.syncDirWithRetry).toHaveBeenCalledWith(
      {
        localDir: "D:/out/WebApiHost",
        remoteDir: "/srv/api",
        username: "root",
        password: "pwd",
        server: "127.0.0.1:22",
        force: false,
      },
      expect.objectContaining({
        signal: ctx.signal,
        waitIfPaused: expect.any(Function),
        onProgress: expect.any(Function),
        onRetry: expect.any(Function),
      })
    );
    expect(currLog.content.uploadFile).toEqual({
      prefix: "已处理（已跳过 1 个）：",
      currNumber: 2,
      totalNumber: 2,
    });
    expect(print).toHaveBeenCalledWith(
      "已同步到 WebApiHost 服务器：上传 1 个，跳过未变更 1 个（比对 5ms，传输 10ms）.",
      "log-success"
    );
  });

  it("差异上传关闭时传 force=true 且日志为全量上传不含比对", async () => {
    const ctx = makeContext();
    mocks.isIncrementalUploadEnabled.mockReturnValue(false);
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      if (name === "read_files") return { code: 0, msg: "", data: ["a.dll", "b.dll"] };
      return { code: 0, msg: "", data: "" };
    });
    mocks.syncDirWithRetry.mockResolvedValue({
      code: 0,
      msg: "",
      data: { total: 2, uploaded: 2, skipped: 0, bytes: 200, scanMs: 0, transferMs: 12 },
    });

    await expect(serverPublish(ctx, dockerServer, serverPathArr, "WebApiHost")).resolves.toBe(true);

    expect(mocks.syncDirWithRetry).toHaveBeenCalledWith(
      expect.objectContaining({ force: true }),
      expect.any(Object)
    );
    expect(ctx.logger.print).toHaveBeenCalledWith(
      "已全量上传 2 个文件到 WebApiHost 服务器（传输 12ms）.",
      "log-success"
    );
    const messages = (ctx.logger.print as ReturnType<typeof vi.fn>).mock.calls.map(([msg]) => String(msg));
    expect(messages.some((msg) => msg.includes("比对"))).toBe(false);
  });

  it("本地目录为空时跳过 syncDirWithRetry 并打印告警与 0 文件日志后继续启动服务", async () => {
    const ctx = makeContext();
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      if (name === "read_files") return { code: 0, msg: "", data: [] };
      return { code: 0, msg: "", data: "" };
    });

    await expect(serverPublish(ctx, dockerServer, serverPathArr, "WebApiHost")).resolves.toBe(true);

    expect(mocks.syncDirWithRetry).not.toHaveBeenCalled();
    expect(ctx.logger.print).toHaveBeenCalledWith(
      "未获取到 WebApiHost 项目的程序集文件，可点击【获取程序集】排查.",
      "log-warning"
    );
    expect(ctx.logger.print).toHaveBeenCalledWith(
      "已将 0 个文件上传到 WebApiHost 服务器.",
      "log-success"
    );
    expect(mocks.cmdInvoke).toHaveBeenCalledWith("execute_remote_command", {
      username: "root",
      password: "pwd",
      server: "127.0.0.1:22",
      command: "docker start webapi",
    });
  });

  it("syncDirWithRetry 返回失败时记录 deployRecorder 失败状态并返回 false", async () => {
    const step = vi.fn().mockResolvedValue(42);
    const done = vi.fn().mockResolvedValue(undefined);
    const finish = vi.fn().mockResolvedValue(undefined);
    const ctx = makeContext({
      deployRecorder: { taskId: 1, runId: "run_1", step, done, finish },
    });
    mocks.cmdInvoke.mockImplementation(async (name: string) => {
      if (name === "read_files") return { code: 0, msg: "", data: ["a.dll"] };
      return { code: 0, msg: "", data: "" };
    });
    mocks.syncDirWithRetry.mockImplementation(async (_args: any, options: any) => {
      options.onRetry?.(1, 10, 3, "连接超时");
      return { code: 1, msg: "", data: "SFTP 连接失败" };
    });

    await expect(serverPublish(ctx, dockerServer, serverPathArr, "WebApiHost")).resolves.toBe(false);

    expect(ctx.logger.print).toHaveBeenCalledWith(
      "目录上传失败，3s 后重试 (1/10)：连接超时",
      "log-warning"
    );
    expect(done).toHaveBeenCalledWith(42, "running", { step: "upload", retryCount: 1 });
    expect(ctx.logger.print).toHaveBeenCalledWith(
      "服务 WebApiHost 发布失败：SFTP 连接失败.",
      "log-error"
    );
    expect(done).toHaveBeenCalledWith(42, "failed", {
      errorMessage: "服务 WebApiHost 发布失败：SFTP 连接失败",
      step: "upload",
    });
    expect(mocks.cmdInvoke).not.toHaveBeenCalledWith(
      "execute_remote_command",
      expect.objectContaining({ command: "docker start webapi" })
    );
  });
});

describe("MCP 无头发布上下文（isMcp）", () => {
  it("isMcp=true 且 isScheduled=false 时写入 triggerType='mcp' 且跳过暂停等待", async () => {
    const ctx = makeContext({ isMcp: true, isScheduled: false });
    ctx.signal.paused = true;

    await expect(checkCanContinueHome(ctx)).resolves.toBeUndefined();

    mocks.cmdInvoke.mockImplementation(async (name: string) =>
      name === "list_files_with_meta"
        ? { code: 0, msg: "", data: [{ name: "Api.dll", modifiedTime: "2026-09-22 09:00:00", size: 10 }] }
        : { code: 0, msg: "", data: [] });
    ctx.confirmBeforeUpload = undefined;

    await projectPublish(ctx);

    expect(mocks.createDeployRecorder).toHaveBeenCalledWith(
      expect.objectContaining({
        triggerType: "mcp",
        source: "home",
      })
    );
  });
});

it("成组认领失败时拉代码、删除和构建的调用数均为零", async () => {
  mocks.leaseCommand.mockImplementation(async (command: string) => command === "workspace_acquire"
    ? { code: -1, data: "WorkspaceBusy 路径已占用" } : { code: 0, data: [] });
  mocks.isPullLatestEnabled.mockReturnValue(true);
  expect(await oneClickPublishing(makeContext())).toBe(false);
  expect(mocks.leaseCommand.mock.calls.some(([name]) => name === "workspace_acquire")).toBe(true);
  expect(mocks.pullLatestCode).not.toHaveBeenCalled();
  expect(mocks.cmdInvoke.mock.calls.filter(([name]) => ["delete_paths", "build_project_release"].includes(name))).toHaveLength(0);
});

it.each(["publish", "schedule", "job"] as const)("%s 来源只申请一次，构建前的扩租冲突保留失败状态", async (ownerKind) => {
  const id = "00000000-0000-4000-8000-000000000001";
  const ctx = makeContext({
    isScheduled: ownerKind === "schedule", isMcp: ownerKind === "job",
    workspaceOwner: { ownerKind, ownerRef: "42" },
  });
  ctx.appconfig.msBuildPath = "D:/msbuild.exe";
  mocks.cmdInvoke.mockImplementation(async (command) => command === "build_project_release"
    ? { code: -1, data: "WorkspaceBusy: path D:/dependency held by other" }
    : { code: 0, data: true });
  expect(await oneClickPublishing(ctx)).toBe(false);
  expect(mocks.leaseCommand.mock.calls.filter(([command]) => command === "workspace_acquire")).toHaveLength(1);
  expect(mocks.leaseCommand).toHaveBeenCalledWith("workspace_acquire", {
    request: expect.objectContaining({ ownerKind, ownerRef: "42" }),
  });
  expect(mocks.pullLatestCode).toHaveBeenCalledTimes(1);
  expect(mocks.cmdInvoke).toHaveBeenCalledWith("delete_paths", expect.objectContaining({ workspaceOperationId: id }));
  expect(mocks.cmdInvoke.mock.calls.filter(([command]) => command === "build_project_release")).toHaveLength(1);
  expect(mocks.leaseCommand).toHaveBeenCalledWith("workspace_finish", { request: { operationId: id, outcome: "failed" } });
  expect(ctx.logger.print).toHaveBeenCalledWith(expect.stringContaining("WorkspaceBusy"), "log-error");
});

it.each(["publish", "schedule", "job"] as const)("%s 来源在空闲目录构建成功后释放原租约", async (ownerKind) => {
  const operationId = "00000000-0000-4000-8000-000000000001";
  const ctx = makeContext({ workspaceOwner: { ownerKind, ownerRef: "42" } });
  ctx.appconfig.msBuildPath = "D:/msbuild.exe";
  mocks.cmdInvoke.mockResolvedValue({ code: 0, msg: "", data: true });

  await expect(buildProjects(ctx)).resolves.toBe(true);

  expect(mocks.leaseCommand.mock.calls.filter(([name]) => name === "workspace_acquire")).toHaveLength(1);
  expect(mocks.cmdInvoke).toHaveBeenCalledWith("build_project_release", expect.objectContaining({ workspaceOperationId: operationId }));
  expect(mocks.leaseCommand).toHaveBeenCalledWith("workspace_finish", { request: { operationId, outcome: "completed" } });
});
