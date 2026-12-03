import { describe, it, expect } from "vitest";
import {
  APP_TYPE_ORDER,
  APP_TYPE_DISPLAY,
  buildAppSections,
  collectActivePublishTargets,
  decideSkipByFileCounts,
  filterAppconfigForDialog,
  isTypeActive,
  type PublishStatusMap,
} from "./publishSections";
// 注意：noUnusedLocals 开启且 vue-tsc 检查测试文件，import 里不得出现未使用的符号（AppTypeKey 未用到，勿引入）

// 测试夹具：最小可用的 configItems（形状对齐 src/types/appconfig.d.ts 的 ConfigItemsType）
const makeConfigItems = () =>
  ({
    webApiHost: {
      clientPath: "D:/src/WebApiHost/bin",
      serverArr: [
        {
          id: 1,
          name: "应用服务器A",
          serverPathArr: [
            { label: "x", value: [{ identity: "ApiSite", path: "D:/Web/Api" }, { identity: "Bff", path: "D:/Web/Bff" }] },
          ],
        },
        { id: 2, name: "应用服务器B", serverPathArr: [{ label: "x", value: [{ identity: "ApiSite", path: "D:/Web/Api2" }] }] },
      ],
    },
    webClient: { clientPath: "D:/src/WebClient/bin", serverArr: [{ id: 3, name: "Web服务器", serverPathArr: [{ label: "x", value: [{ identity: "Web", path: "D:/Web/Client" }] }] }] },
    scheduleServer: { clientPath: "", serverArr: [] },
    spcMonitor: { clientPath: "", serverArr: [] },
    wpfClient: {
      clientPath: "D:/src/WpfClient/bin",
      generateDirJson: JSON.stringify(["Plugins", "Lib"]),
      isCompress: 1,
      compressFileJson: JSON.stringify(["Plugins.zip"]),
      serverId: 9,
      serverName: "Wpf服务器",
      serverPath: "D:/Wpf/Publish",
    },
    isRebuild: 0,
    isBackup: 0,
    isNewVersion: false,
  }) as any;

const allPending: PublishStatusMap = { webApiHost: "pending", webClient: "pending", scheduleServer: "pending", wpfClient: "pending", spcMonitor: "pending" };

describe("APP_TYPE_ORDER", () => {
  it("顺序与原 getConfigItemHosts/serviceNames 一致（决定编译顺序，不可调整）", () => {
    expect(APP_TYPE_ORDER.map((t) => t.key)).toEqual(["webApiHost", "scheduleServer", "webClient", "spcMonitor", "wpfClient"]);
    expect(APP_TYPE_ORDER.map((t) => t.pascal)).toEqual(["WebApiHost", "ScheduleServer", "WebClient", "SpcMonitor", "WpfClient"]);
  });
  it("展示顺序与原模板 5 张表格一致", () => {
    expect(APP_TYPE_DISPLAY).toEqual(["webApiHost", "webClient", "scheduleServer", "wpfClient", "spcMonitor"]);
  });
});

describe("isTypeActive", () => {
  it("clientPath 为空一律不参与", () => {
    expect(isTypeActive("", "pending")).toBe(false);
    expect(isTypeActive(null, "pending")).toBe(false);
  });
  it("已发布类型跳过（失败续发语义），其余状态参与", () => {
    expect(isTypeActive("D:/x", "published")).toBe(false);
    expect(isTypeActive("D:/x", "pending")).toBe(true);
    expect(isTypeActive("D:/x", "publishing")).toBe(true);
    expect(isTypeActive("D:/x", "failed")).toBe(true);
  });
  it("已移除类型不参与编译/发布（多选移除语义）", () => {
    expect(isTypeActive("D:/x", "removed")).toBe(false);
  });
});

describe("collectActivePublishTargets", () => {
  it("按固定发布顺序收集实际消费的服务器字段，且不修改输入", () => {
    const items = makeConfigItems();
    const snapshot = JSON.stringify(items);

    expect(collectActivePublishTargets(items, allPending)).toEqual({
      targets: [
        { key: "webApiHost", id: 1, name: "应用服务器A", paths: ["D:/Web/Api", "D:/Web/Bff"] },
        { key: "webApiHost", id: 2, name: "应用服务器B", paths: ["D:/Web/Api2"] },
        { key: "webClient", id: 3, name: "Web服务器", paths: ["D:/Web/Client"] },
        { key: "wpfClient", id: 9, name: "Wpf服务器", paths: ["D:/Wpf/Publish"] },
      ],
      issues: [],
    });
    expect(JSON.stringify(items)).toBe(snapshot);
  });

  it("四项被移除后只保留 WpfClient 的旧字段目标与发布路径", () => {
    const items = makeConfigItems();

    expect(collectActivePublishTargets(items, {
      ...allPending,
      webApiHost: "removed",
      scheduleServer: "removed",
      webClient: "removed",
      spcMonitor: "removed",
    }).targets).toEqual([
      { key: "wpfClient", id: 9, name: "Wpf服务器", paths: ["D:/Wpf/Publish"] },
    ]);
  });

  it("同一服务多个服务器和路径均携带本次发布路径", () => {
    const items = makeConfigItems();

    expect(collectActivePublishTargets(items, allPending).targets.slice(0, 2)).toEqual([
      {
        key: "webApiHost",
        id: 1,
        name: "应用服务器A",
        paths: ["D:/Web/Api", "D:/Web/Bff"],
      },
      { key: "webApiHost", id: 2, name: "应用服务器B", paths: ["D:/Web/Api2"] },
    ]);
  });

  it("WpfClient 路径取 serverPath，且统一分隔符和尾斜杠", () => {
    const items = makeConfigItems();
    items.wpfClient.serverPath = "D:\\Wpf\\Publish\\";
    items.wpfClient.serverArr = [{
      id: 99,
      name: "不参与发布",
      serverPathArr: [{ label: "x", value: [{ identity: "Wrong", path: "D:/Wrong" }] }],
    }];

    expect(collectActivePublishTargets(items, allPending).targets).toContainEqual({
      key: "wpfClient",
      id: 9,
      name: "Wpf服务器",
      paths: ["D:/Wpf/Publish"],
    });
  });

  it.each(["webApiHost", "scheduleServer", "webClient", "spcMonitor"] as const)(
    "%s 的服务器数组为空时报告缺少发布目标",
    (key) => {
      const items = makeConfigItems();
      items[key].clientPath = "D:/src/active";
      items[key].serverArr = [];

      expect(collectActivePublishTargets(items, allPending).issues).toContainEqual({ key, reason: "missing-target" });
    }
  );

  it.each([undefined, {}])("缺失或非数组 serverArr 同样报告缺少目标", (serverArr) => {
    const items = makeConfigItems();
    items.webApiHost.serverArr = serverArr as any;

    expect(collectActivePublishTargets(items, allPending).issues).toContainEqual({
      key: "webApiHost",
      reason: "missing-target",
    });
  });

  it("检查多服务器数组的每一条记录，不只检查第一台", () => {
    const items = makeConfigItems();
    items.webApiHost.serverArr[1].id = 0;

    expect(collectActivePublishTargets(items, allPending).issues).toContainEqual({
      key: "webApiHost",
      reason: "invalid-id",
    });
  });

  it("不能用仅 UI 的 serverIds 放行空 serverArr", () => {
    const items = makeConfigItems();
    items.webApiHost.serverIds = [1];
    items.webApiHost.serverArr = [];

    expect(collectActivePublishTargets(items, allPending).issues).toContainEqual({
      key: "webApiHost",
      reason: "missing-target",
    });
  });

  it("WpfClient 只读取旧 serverId，忽略 serverArr 是否为空", () => {
    const items = makeConfigItems();
    items.wpfClient.serverArr = [];
    items.wpfClient.serverId = 19;
    items.wpfClient.serverName = "旧版 Wpf 服务器";

    expect(collectActivePublishTargets(items, allPending)).toMatchObject({
      targets: expect.arrayContaining([{ key: "wpfClient", id: 19, name: "旧版 Wpf 服务器", paths: ["D:/Wpf/Publish"] }]),
      issues: [],
    });
  });

  it("WpfClient 旧 serverId 缺失时，即使新数组非空也报告缺少目标", () => {
    const items = makeConfigItems();
    items.wpfClient.serverId = null;
    items.wpfClient.serverArr = [{ id: 9, name: "不参与发布", serverPathArr: [] }];

    expect(collectActivePublishTargets(items, allPending).issues).toContainEqual({
      key: "wpfClient",
      reason: "missing-target",
    });
  });

  it("WpfClient 的非正安全整数旧 ID 报告非法", () => {
    const items = makeConfigItems();
    items.wpfClient.serverId = -1;

    expect(collectActivePublishTargets(items, allPending).issues).toContainEqual({
      key: "wpfClient",
      reason: "invalid-id",
    });
  });

  it.each(["pending", "failed", "publishing"] as const)("%s 状态仍参与检查", (status) => {
    const items = makeConfigItems();
    items.webApiHost.serverArr = [];

    expect(collectActivePublishTargets(items, { ...allPending, webApiHost: status }).issues).toContainEqual({
      key: "webApiHost",
      reason: "missing-target",
    });
  });

  it("已发布、已移除或 clientPath 为空的模块不参与检查", () => {
    const items = makeConfigItems();
    items.webApiHost.serverArr = [];
    items.webClient.serverArr = [];
    items.wpfClient.serverId = null;
    items.spcMonitor.clientPath = "";

    const result = collectActivePublishTargets(items, {
      ...allPending,
      webApiHost: "published",
      webClient: "removed",
      wpfClient: "published",
    });
    expect(result.issues).not.toContainEqual({ key: "webApiHost", reason: "missing-target" });
    expect(result.issues).not.toContainEqual({ key: "webClient", reason: "missing-target" });
    expect(result.issues).not.toContainEqual({ key: "wpfClient", reason: "missing-target" });
    expect(result.issues).not.toContainEqual({ key: "spcMonitor", reason: "missing-target" });
  });

  it("同服务器拆分为多条 serverArr 时按 server.id 合并路径并去重，同时保留非法 ID 检查", () => {
    const items = makeConfigItems();
    items.webApiHost.serverArr = [
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s1", path: "D:\\SMOM\\WebApiHost8031\\" }] }] },
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s2", path: "D:\\SMOM\\WebApiHost8032" }] }] },
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s3", path: "D:/SMOM/WebApiHost8031" }] }] },
      { id: 0, name: "非法服务器", serverPathArr: [{ label: "", value: [{ identity: "bad", path: "D:/SMOM/Bad" }] }] },
    ];

    const result = collectActivePublishTargets(items, {
      ...allPending,
      webClient: "removed",
      wpfClient: "removed",
    });

    expect(result).toEqual({
      targets: [
        {
          key: "webApiHost",
          id: 1,
          name: "中恒-正式",
          paths: ["D:/SMOM/WebApiHost8031", "D:/SMOM/WebApiHost8032"],
        },
      ],
      issues: [{ key: "webApiHost", reason: "invalid-id" }],
    });
  });
});

describe("buildAppSections", () => {
  it("未配置类型不出现；已配置类型按展示顺序生成", () => {
    const sections = buildAppSections(makeConfigItems(), allPending);
    expect(sections.map((s) => s.key)).toEqual(["webApiHost", "webClient", "wpfClient"]);
  });

  it("server 类型摘要统计服务器数与发布路径数", () => {
    const api = buildAppSections(makeConfigItems(), allPending).find((s) => s.key === "webApiHost")!;
    expect(api.summary).toBe("2 台服务器 · 3 个发布路径");
    expect(api.servers).toHaveLength(2);
    expect(api.servers[0].paths).toEqual([
      { identity: "ApiSite", path: "D:/Web/Api" },
      { identity: "Bff", path: "D:/Web/Bff" },
    ]);
  });

  it("wpf 类型解析 JSON 字段并生成摘要", () => {
    const wpf = buildAppSections(makeConfigItems(), allPending).find((s) => s.key === "wpfClient")!;
    expect(wpf.kind).toBe("wpf");
    expect(wpf.wpf!.generateDirs).toEqual(["Plugins", "Lib"]);
    expect(wpf.wpf!.compressFiles).toEqual(["Plugins.zip"]);
    expect(wpf.wpf!.isCompress).toBe(true);
    expect(wpf.summary).toBe("压缩打包 · Wpf服务器");
  });

  it("JSON 字段损坏不抛错，回退空数组", () => {
    const items = makeConfigItems();
    items.wpfClient.generateDirJson = "{bad json";
    const wpf = buildAppSections(items, allPending).find((s) => s.key === "wpfClient")!;
    expect(wpf.wpf!.generateDirs).toEqual([]);
  });

  it("未配置但状态为 removed 的类型保留展示（禁用态）", () => {
    const items = makeConfigItems();
    items.webClient.clientPath = "";
    const sections = buildAppSections(items, { ...allPending, webClient: "removed" });
    expect(sections.map((s) => s.key)).toContain("webClient");
    expect(sections.find((s) => s.key === "webClient")!.status).toBe("removed");
  });

  it("configItems 为空对象时返回空数组", () => {
    expect(buildAppSections({} as any, allPending)).toEqual([]);
  });

  it("同服务器拆分为多条 serverArr 时按 server.id 聚合展示与计数", () => {
    const items = makeConfigItems();
    items.webApiHost.serverArr = [
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8031", path: "D:/8031" }] }] },
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8032", path: "D:/8032" }] }] },
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8033", path: "D:/8033" }] }] },
    ];

    const api = buildAppSections(items, allPending).find((s) => s.key === "webApiHost")!;
    expect(api.summary).toBe("1 台服务器 · 3 个发布路径");
    expect(api.servers).toHaveLength(1);
    expect(api.servers[0].paths).toEqual([
      { identity: "s8031", path: "D:/8031" },
      { identity: "s8032", path: "D:/8032" },
      { identity: "s8033", path: "D:/8033" },
    ]);
  });
});

describe("filterAppconfigForDialog", () => {
  it("published 类型的 clientPath 置空且生成新子对象；其余类型保持原引用（保留原共享突变语义）", () => {
    const appconfig = { id: 1, configItems: makeConfigItems() } as any;
    const status: PublishStatusMap = { ...allPending, webApiHost: "published" };
    const filtered = filterAppconfigForDialog(appconfig, status);
    expect(filtered.configItems.webApiHost.clientPath).toBe("");
    expect(filtered.configItems.webApiHost).not.toBe(appconfig.configItems.webApiHost);
    expect(filtered.configItems.webClient).toBe(appconfig.configItems.webClient);
    expect(filtered.configItems).not.toBe(appconfig.configItems);
    expect(appconfig.configItems.webApiHost.clientPath).toBe("D:/src/WebApiHost/bin"); // 原对象不被篡改
  });
  it("removed 类型的 clientPath 同样置空（生成发布文件对话框不出现已移除类型）", () => {
    const appconfig = { id: 1, configItems: makeConfigItems() } as any;
    const status: PublishStatusMap = { ...allPending, wpfClient: "removed" };
    const filtered = filterAppconfigForDialog(appconfig, status);
    expect(filtered.configItems.wpfClient.clientPath).toBe("");
    expect(appconfig.configItems.wpfClient.clientPath).toBe("D:/src/WpfClient/bin"); // 原对象不被篡改
  });
});

describe("decideSkipByFileCounts", () => {
  it("部分命中：计数 0 的进跳过名单，非 0 不进，allEmpty 为 false", () => {
    const decision = decideSkipByFileCounts([
      { key: "webApiHost", count: 0 },
      { key: "webClient", count: 12 },
    ]);
    expect(decision.allEmpty).toBe(false);
    expect(decision.skipped).toEqual([{ key: "webApiHost", pascal: "WebApiHost" }]);
  });

  it("全命中：跳过名单为空", () => {
    const decision = decideSkipByFileCounts([{ key: "webApiHost", count: 5 }]);
    expect(decision.allEmpty).toBe(false);
    expect(decision.skipped).toEqual([]);
  });

  it("全部计数为 0：allEmpty 为 true（全空中止信号）", () => {
    const decision = decideSkipByFileCounts([
      { key: "webApiHost", count: 0 },
      { key: "wpfClient", count: 0 },
    ]);
    expect(decision.allEmpty).toBe(true);
  });

  it("空入参（active 为 0，失败续发边界）：不触发全空", () => {
    expect(decideSkipByFileCounts([])).toEqual({ allEmpty: false, skipped: [] });
  });

  it("计数未知（null）不进跳过名单，也不触发全空", () => {
    const decision = decideSkipByFileCounts([
      { key: "webApiHost", count: 0 },
      { key: "scheduleServer", count: null },
    ]);
    expect(decision.allEmpty).toBe(false);
    expect(decision.skipped).toEqual([{ key: "webApiHost", pascal: "WebApiHost" }]);
  });

  it("保持入参顺序，且 pascal 取自 APP_TYPE_ORDER", () => {
    const decision = decideSkipByFileCounts([
      { key: "spcMonitor", count: 0 },
      { key: "webApiHost", count: 0 },
    ]);
    expect(decision.skipped).toEqual([
      { key: "spcMonitor", pascal: "SpcMonitor" },
      { key: "webApiHost", pascal: "WebApiHost" },
    ]);
  });
});
