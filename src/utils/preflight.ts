import { cmdInvoke } from "@/utils/command";
import { normalizeWpfClientServer } from "@/utils/wpfClientConfig";
import { isTypeActive, type PublishStatusMap } from "@/views/home/publishSections";

export type PreflightLevel = "ok" | "warn" | "error";

export type PreflightItem = {
  id: string;
  title: string;
  level: PreflightLevel;
  detail: string;
};

export type PreflightReport = {
  items: PreflightItem[];
  errorCount: number;
  warnCount: number;
  passed: boolean;
  durationMs: number;
};

export type PreflightOptions = {
  appconfig: RowAppconfigType;
  resolveServer: (serverId: number) => Promise<RowServerType | null>;
  checkRemoteService: boolean;
  /** 是否检查 MSBuild 路径（一键发布与手动预检弹窗默认 true；手动发布不编译可传 false） */
  checkMsBuild?: boolean;
  /** 可选发布状态表：传入时自动跳过 removed / published 的模块 */
  statusMap?: PublishStatusMap;
};

export function isPreflightEnabled(configItems?: ConfigItemsType | null): boolean {
  if (!configItems) return true;
  return configItems.isPreflight !== 0;
}

export async function runPreflight(options: PreflightOptions): Promise<PreflightReport> {
  const startedAt = Date.now();
  const { appconfig, statusMap } = options;
  const checkMsBuild = options.checkMsBuild ?? true;
  const configItems = appconfig.configItems;
  const items: PreflightItem[] = [];
  if (!configItems) {
    items.push({
      id: "config",
      title: "发布配置",
      level: "error",
      detail: "应用配置内容为空或格式无效，请检查应用配置。",
    });
    return { items, errorCount: 1, warnCount: 0, passed: false, durationMs: Date.now() - startedAt };
  }

  const enabledServices = collectServices(configItems, statusMap);
  if (enabledServices.length === 0) {
    items.push({
      id: "config",
      title: "发布配置",
      level: "error",
      detail: "未配置任何要发布的服务，请先在应用配置中填写发布路径。",
    });
  }
  for (const svc of enabledServices) {
    items.push({
      id: `config-${svc.key}`,
      title: `${svc.title} 配置`,
      level: svc.problem ? "error" : "ok",
      detail: svc.problem || "配置完整",
    });
  }

  if (checkMsBuild) {
    const msBuildPath = (appconfig.msBuildPath ?? "").replace(/[\\/]+$/, "");
    if (!msBuildPath) {
      items.push({ id: "msbuild", title: "MSBuild 路径", level: "error", detail: "MSBuild 路径为空，请先设置。" });
    } else {
      const existsRes = await cmdInvoke<boolean>("exists", { path: msBuildPath });
      items.push({
        id: "msbuild",
        title: "MSBuild 路径",
        level: existsRes.code === 0 ? "ok" : "error",
        detail: existsRes.code === 0 ? msBuildPath : `路径不存在：${msBuildPath}`,
      });
    }
  }

  items.push({
    id: "backup",
    title: "发布前备份",
    level: configItems.isBackup === 1 ? "ok" : "warn",
    detail: configItems.isBackup === 1 ? "已开启发布前备份，支持一键回滚。" : "未开启发布前备份，发布失败后无法一键回滚。",
  });

  const serverIds = Array.from(new Set(enabledServices.flatMap((s) => s.serverIds)));
  const serverMap = new Map<number, RowServerType>();
  for (const id of serverIds) {
    const s = await options.resolveServer(id);
    if (s) serverMap.set(id, s);
    else items.push({ id: `server-${id}`, title: `服务器[ID:${id}]`, level: "error", detail: "服务器记录不存在" });
  }

  await Promise.all(
    Array.from(serverMap.values()).map(async (server) => {
      const address = `${server.ip}:${server.port}`;
      const r = await cmdInvoke<boolean>("server_connection", {
        username: server.account,
        password: server.pwd,
        server: address,
      });
      const name = server.name ?? address;
      items.push({
        id: `ssh-${server.id}`,
        title: `服务器连通性[${name}]`,
        level: r.code === 0 ? "ok" : "error",
        detail: r.code === 0 ? address : `连接 ${name} 失败：${String(r.data)}`,
      });
    })
  );

  if (options.checkRemoteService) {
    const targets = enabledServices.flatMap((s) => s.instances.map((i) => ({ ...i, serviceTitle: s.title })));
    await Promise.all(
      targets.map(async (t) => {
        const server = serverMap.get(t.serverId);
        if (!server) return;
        const address = `${server.ip}:${server.port}`;
        const command = server.os === 2 ? `docker inspect "${t.identity}"` : `sc query "${t.identity}"`;
        const r = await cmdInvoke<string>("execute_remote_command", {
          username: server.account,
          password: server.pwd,
          server: address,
          command,
          retryCount: 1,
        });
        const out = String(r.data ?? "");
        const exists = r.code === 0 && (server.os === 2 ? !out.includes("No such object") : out.includes("SERVICE_NAME"));
        items.push({
          id: `service-${t.key}`,
          title: `${t.serviceTitle} 服务[${t.identity}]（${server.name ?? address}）`,
          level: exists ? "ok" : "warn",
          detail: exists ? "服务存在" : "未检测到该服务，发布时将无法启停。",
        });
      })
    );
  }

  const errorCount = items.filter((i) => i.level === "error").length;
  const warnCount = items.filter((i) => i.level === "warn").length;
  return { items, errorCount, warnCount, passed: errorCount === 0, durationMs: Date.now() - startedAt };
}

type EnabledService = {
  key: string;
  title: string;
  serverIds: number[];
  instances: { key: string; serverId: number; identity: string }[];
  problem: string;
};

function isEnabled(clientPath: string | null | undefined, status?: PublishStatusMap[keyof PublishStatusMap]): boolean {
  if (status) return isTypeActive(clientPath, status);
  return Boolean(clientPath && clientPath.trim() !== "");
}

function collectServices(ci: ConfigItemsType, statusMap?: PublishStatusMap): EnabledService[] {
  const list: EnabledService[] = [];
  const pairs: [keyof PublishStatusMap, string, { clientPath: string | null; serverArr: SelectServerType[] } | undefined][] = [
    ["webApiHost", "WebApiHost", ci.webApiHost],
    ["scheduleServer", "ScheduleServer", ci.scheduleServer],
    ["webClient", "WebClient", ci.webClient],
    ["spcMonitor", "SpcMonitor", ci.spcMonitor],
  ];
  for (const [key, title, cfg] of pairs) {
    if (isEnabled(cfg?.clientPath, statusMap?.[key])) {
      list.push(buildService(title, title, cfg?.serverArr ?? []));
    }
  }
  if (isEnabled(ci.wpfClient?.clientPath, statusMap?.wpfClient)) {
    // 浅拷贝后再归一化，保证 runPreflight 严格只读不修改调用方配置
    const wpfCopy: WpfClientConfigType = {
      ...ci.wpfClient,
      serverIds: [...(ci.wpfClient.serverIds ?? [])],
      serverArr: [...(ci.wpfClient.serverArr ?? [])],
    };
    normalizeWpfClientServer(wpfCopy);
    const built = buildService("WpfClient", "WpfClient", wpfCopy.serverArr);
    list.push({
      ...built,
      problem: built.problem.split("；").filter((t) => t && !t.includes("服务标识")).join("；"),
      instances: [],
    });
  }
  return list;
}

function buildService(key: string, title: string, serverArr: SelectServerType[]): EnabledService {
  const serverIds: number[] = [];
  const instances: { key: string; serverId: number; identity: string }[] = [];
  const problems: string[] = [];
  if (serverArr.length < 1) problems.push("未选择发布服务器");
  for (const srv of serverArr) {
    const name = srv.name ?? "";
    if (!srv.id) {
      problems.push("存在未选择服务器的配置项");
      continue;
    }
    serverIds.push(srv.id);
    const vals = (srv.serverPathArr ?? []).flatMap((p) => p.value ?? []);
    if (vals.length < 1) problems.push(`服务器[${name}]未配置发布路径`);
    for (const v of vals) {
      if (!v.path) { problems.push(`服务器[${name}]存在发布路径为空的配置`); continue; }
      if (!v.identity) { problems.push(`服务器[${name}]存在服务标识为空的配置`); continue; }
      instances.push({ key: `${key}|${srv.id}|${v.identity}|${v.path}`, serverId: srv.id, identity: v.identity });
    }
  }
  return { key, title, serverIds, instances, problem: problems.join("；") };
}
