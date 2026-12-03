const MULTI_PATH_MODULE_KEYS = [
  "webApiHost",
  "scheduleServer",
  "webClient",
  "spcMonitor",
] as const;

const isValidServerId = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0;

const clonePathArr = (arr: any[] | null | undefined): any[] =>
  Array.isArray(arr)
    ? arr.map((item) => ({
        ...item,
        value: Array.isArray(item?.value) ? item.value.map((v: any) => ({ ...v })) : [],
      }))
    : [];

/**
 * 合并同 server.id 的重复 serverArr 条目（纯函数，不修改原输入）。
 * 仅合并合法正安全整数 id；非法/空 id 与 falsy 脏项保留为非法条目，确保上游校验仍能报出 invalid-id。
 */
export function mergeDuplicateServerArr(
  serverArr: any[] | null | undefined
): any[] {
  if (!Array.isArray(serverArr) || serverArr.length === 0) return [];
  const merged: any[] = [];
  const byId = new Map<number, any>();

  for (const server of serverArr) {
    if (!server || typeof server !== "object") {
      merged.push({ id: null, name: null, serverPathArr: [] });
      continue;
    }
    const paths = clonePathArr(server.serverPathArr);
    if (!isValidServerId(server.id)) {
      merged.push({ ...server, serverPathArr: paths });
      continue;
    }
    const existing = byId.get(server.id);
    if (existing) {
      existing.serverPathArr.push(...paths);
      if (!existing.name && server.name) existing.name = server.name;
    } else {
      const entry: any = {
        ...server,
        serverPathArr: paths,
      };
      byId.set(server.id, entry);
      merged.push(entry);
    }
  }
  return merged;
}

/** 就地归一化 4 个多路径服务模块的 serverArr 与 serverIds（供编辑弹窗复用） */
export function normalizeConfigItemsServers(
  configItems: any | null | undefined
): void {
  if (!configItems) return;
  for (const key of MULTI_PATH_MODULE_KEYS) {
    const moduleConfig = configItems[key];
    if (!moduleConfig) continue;
    if (Array.isArray(moduleConfig.serverArr)) {
      moduleConfig.serverArr = mergeDuplicateServerArr(moduleConfig.serverArr);
    }
    if (Array.isArray(moduleConfig.serverIds)) {
      const seen = new Set<number>();
      const dedupedIds: number[] = [];
      for (const id of moduleConfig.serverIds) {
        if (!seen.has(id)) {
          seen.add(id);
          dedupedIds.push(id);
        }
      }
      moduleConfig.serverIds = dedupedIds;
    }
  }
}
