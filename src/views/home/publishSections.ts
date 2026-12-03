// 发布页应用类型面板的数据模型（纯函数，供 home/index.vue 消费）
import { safeJsonParse } from "@/utils/safeJsonParse";
import { mergeDuplicateServerArr } from "@/utils/serverArrNormalize";

// 应用类型 key = configItems 字段名
export type AppTypeKey = "webApiHost" | "scheduleServer" | "webClient" | "wpfClient" | "spcMonitor";
// 面板状态徽标：待发布/发布中/已发布/发布失败/已移除
export type PublishStatus = "pending" | "publishing" | "published" | "failed" | "removed";
export type PublishStatusMap = Record<AppTypeKey, PublishStatus>;

// 逻辑顺序 = 原 getConfigItemHosts / serviceNames 的既有顺序（影响编译顺序与部署记录，禁止调整）
export const APP_TYPE_ORDER: ReadonlyArray<{ key: AppTypeKey; pascal: string; csprojFile: string }> = [
  { key: "webApiHost", pascal: "WebApiHost", csprojFile: "SIE.WebApiHost.csproj" },
  { key: "scheduleServer", pascal: "ScheduleServer", csprojFile: "SIE.ScheduleServer.csproj" },
  { key: "webClient", pascal: "WebClient", csprojFile: "WebClient.csproj" },
  { key: "spcMonitor", pascal: "SpcMonitor", csprojFile: "SIE.SpcMonitor.csproj" },
  { key: "wpfClient", pascal: "WpfClient", csprojFile: "WpfClient.csproj" },
];

// 展示顺序 = 原模板 5 张表格的出现顺序
export const APP_TYPE_DISPLAY: ReadonlyArray<AppTypeKey> = ["webApiHost", "webClient", "scheduleServer", "wpfClient", "spcMonitor"];

// 该类型是否参与编译/发布：原 if (!clientPath) 语义 + "已发布跳过"的失败续发语义 + "已移除跳过"（多选移除）
// 使用类型谓词将 clientPath 窄化为 string，确保调用处后续 clientPath 类型安全
export const isTypeActive = (clientPath: string | null | undefined, status: PublishStatus): clientPath is string =>
  Boolean(clientPath) && status !== "published" && status !== "removed";

export interface PublishServerTarget {
  key: AppTypeKey;
  id: number;
  name: string;
  paths: string[];
}

export interface PublishTargetIssue {
  key: AppTypeKey;
  reason: "missing-target" | "invalid-id";
}

export interface PublishTargetCheck {
  targets: PublishServerTarget[];
  issues: PublishTargetIssue[];
}

const isPositiveSafeInteger = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0;

// 按发布引擎实际读取的字段收集目标：四个多服务器模块读 serverArr，WpfClient 读旧 serverId。
// 不访问数据库、不修改配置；入口层据此统一执行存在性校验。
export function collectActivePublishTargets(configItems: ConfigItemsType, status: PublishStatusMap): PublishTargetCheck {
  const targets: PublishServerTarget[] = [];
  const issues: PublishTargetIssue[] = [];
  const addIssue = (key: AppTypeKey, reason: PublishTargetIssue["reason"]) => {
    if (!issues.some((issue) => issue.key === key && issue.reason === reason)) {
      issues.push({ key, reason });
    }
  };

  for (const { key } of APP_TYPE_ORDER) {
    const item = (configItems as any)?.[key];
    if (!isTypeActive(item?.clientPath, status[key])) continue;

    if (key === "wpfClient") {
      if (item.serverId === null || item.serverId === undefined) {
        addIssue(key, "missing-target");
      } else if (!isPositiveSafeInteger(item.serverId)) {
        addIssue(key, "invalid-id");
      } else {
        const path = String(item.serverPath ?? "").replace(/\\/g, "/").replace(/\/+$/, "");
        targets.push({ key, id: item.serverId, name: String(item.serverName ?? ""), paths: path ? [path] : [] });
      }
      continue;
    }

    if (!Array.isArray(item.serverArr) || item.serverArr.length === 0) {
      addIssue(key, "missing-target");
      continue;
    }
    for (const server of mergeDuplicateServerArr(item.serverArr)) {
      if (!isPositiveSafeInteger(server?.id)) {
        addIssue(key, "invalid-id");
        continue;
      }
      const paths = Array.from(
        new Set(
          (Array.isArray(server.serverPathArr) ? server.serverPathArr : [])
            .flatMap((serverPath: any) => Array.isArray(serverPath?.value) ? serverPath.value : [])
            .map((pathValue: any) => String(pathValue?.path ?? "").replace(/\\/g, "/").replace(/\/+$/, ""))
            .filter(Boolean)
        )
      );
      targets.push({ key, id: server.id, name: String(server.name ?? ""), paths });
    }
  }

  return { targets, issues };
}

export interface AppSectionPath {
  identity: string;
  path: string;
}
export interface AppSectionServer {
  name: string;
  paths: AppSectionPath[];
}
export interface WpfSectionInfo {
  generateDirs: string[];
  isCompress: boolean;
  compressFiles: string[];
  serverName: string;
  serverPath: string;
}
export interface AppSection {
  key: AppTypeKey;
  name: string; // Pascal 名，与日志文案一致
  tagType: "primary" | "success" | "warning" | "danger" | "info";
  kind: "server" | "wpf";
  clientPath: string;
  status: PublishStatus;
  summary: string;
  servers: AppSectionServer[];
  pathCount: number;
  wpf?: WpfSectionInfo;
}

const TAG_TYPE: Record<AppTypeKey, AppSection["tagType"]> = {
  webApiHost: "primary",
  webClient: "success",
  scheduleServer: "warning",
  wpfClient: "danger",
  spcMonitor: "info",
};
const PASCAL: Record<AppTypeKey, string> = {
  webApiHost: "WebApiHost",
  webClient: "WebClient",
  scheduleServer: "ScheduleServer",
  wpfClient: "WpfClient",
  spcMonitor: "SpcMonitor",
};

// JSON 数组字段的安全解析：损坏返回 []（原模板 showGenerateDir/showCompressFile 为裸 parse；
// 现基于全局 safeJsonParse 实现，避免两套安全解析并存漂移；空值早退保持无告警的原有行为）
const safeParseArray = (raw: string | null | undefined): string[] => {
  if (!raw) return [];
  const parsed = safeJsonParse<string[]>(raw, []);
  return Array.isArray(parsed) ? parsed.map(String) : [];
};

const countPaths = (servers: AppSectionServer[]): number => servers.reduce((n, s) => n + s.paths.length, 0);

// 由 configItems + 状态生成折叠面板模型：未配置（clientPath 空）不显示；已移除保留禁用态展示
export function buildAppSections(configItems: ConfigItemsType, status: PublishStatusMap): AppSection[] {
  if (!configItems) return [];
  const sections: AppSection[] = [];
  for (const key of APP_TYPE_DISPLAY) {
    const item = (configItems as any)[key];
    if (!item) continue;
    const clientPath = String(item.clientPath || "");
    if (!clientPath && status[key] !== "removed") continue;

    if (key === "wpfClient") {
      const wpf: WpfSectionInfo = {
        generateDirs: safeParseArray(item.generateDirJson),
        isCompress: item.isCompress == 1,
        compressFiles: safeParseArray(item.compressFileJson),
        serverName: String(item.serverName || ""),
        serverPath: String(item.serverPath || ""),
      };
      sections.push({
        key,
        name: PASCAL[key],
        tagType: TAG_TYPE[key],
        kind: "wpf",
        clientPath,
        status: status[key],
        summary: `${wpf.isCompress ? "压缩打包" : "直接拷贝"} · ${wpf.serverName || "未选择服务器"}`,
        servers: [],
        pathCount: 0,
        wpf,
      });
      continue;
    }

    const servers: AppSectionServer[] = mergeDuplicateServerArr(item.serverArr).map((s: any) => ({
      name: String(s.name || ""),
      paths: (s.serverPathArr || []).flatMap((p: any) =>
        (p.value || []).map((v: any) => ({ identity: String(v.identity || ""), path: String(v.path || "") }))
      ),
    }));
    sections.push({
      key,
      name: PASCAL[key],
      tagType: TAG_TYPE[key],
      kind: "server",
      clientPath,
      status: status[key],
      summary: `${servers.length} 台服务器 · ${countPaths(servers)} 个发布路径`,
      servers,
      pathCount: countPaths(servers),
    });
  }
  return sections;
}

// 生成发布文件对话框的过滤副本：published / removed 类型的 clientPath 置空（对话框按 clientPath 控制显隐，见其模板 44/73/104/133/162 行）
// 浅拷贝仅对这两种状态新建子对象，其余类型保持引用共享（保留原 Object.assign 的共享突变语义）
export function filterAppconfigForDialog(appconfig: RowAppconfigType, status: PublishStatusMap): RowAppconfigType {
  const configItems = { ...(appconfig.configItems as any) };
  for (const { key } of APP_TYPE_ORDER) {
    if ((status[key] === "published" || status[key] === "removed") && configItems[key]) {
      configItems[key] = { ...configItems[key], clientPath: "" };
    }
  }
  return { ...appconfig, configItems };
}

// ===== DLL 范围无命中跳过（需求：20260914-DLL范围无命中服务自动跳过） =====

/** 单个 active 服务的输出文件计数；null = 扫描失败（计数未知，保守不跳过、不参与全空判定） */
export interface ServiceFileCount {
  key: AppTypeKey;
  count: number | null;
}

/** 零命中跳过决策；allEmpty 为 true 时调用方必须直接中止发布且不做任何标记 */
export interface SkipDecision {
  allEmpty: boolean;
  skipped: ReadonlyArray<{ key: AppTypeKey; pascal: string }>;
}

/**
 * 由计数表得出跳过名单：
 * - count === 0 → 跳过；
 * - count === null（未知）→ 不跳过，也不参与全空判定；
 * - 空入参（active 为 0）→ 不触发全空（失败续发的重试边界）。
 */
export const decideSkipByFileCounts = (counts: readonly ServiceFileCount[]): SkipDecision => ({
  allEmpty: counts.length > 0 && counts.every((entry) => entry.count === 0),
  skipped: counts
    .filter((entry) => entry.count === 0)
    .map(({ key }) => ({
      key,
      pascal: APP_TYPE_ORDER.find((item) => item.key === key)?.pascal ?? key,
    })),
});
