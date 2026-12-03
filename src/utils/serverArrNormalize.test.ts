import { describe, expect, it } from "vitest";
import {
  mergeDuplicateServerArr,
  normalizeConfigItemsServers,
} from "./serverArrNormalize";
import type { SelectServerType } from "@/types/server";
import type { ConfigItemsType } from "@/types/appconfig";

describe("mergeDuplicateServerArr", () => {
  it("将同 id 的重复服务器条目合并为单条并顺序拼接 serverPathArr，不修改原输入", () => {
    const input: SelectServerType[] = [
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8031", path: "D:\\8031" }] }] },
      { id: 2, name: "节点B", serverPathArr: [{ label: "", value: [{ identity: "b1", path: "D:\\b1" }] }] },
      { id: 1, name: "中恒-正式", serverPathArr: [{ label: "", value: [{ identity: "s8032", path: "D:\\8032" }] }] },
    ];
    const snapshot = JSON.stringify(input);

    const merged = mergeDuplicateServerArr(input);

    expect(merged).toEqual([
      {
        id: 1,
        name: "中恒-正式",
        serverPathArr: [
          { label: "", value: [{ identity: "s8031", path: "D:\\8031" }] },
          { label: "", value: [{ identity: "s8032", path: "D:\\8032" }] },
        ],
      },
      {
        id: 2,
        name: "节点B",
        serverPathArr: [{ label: "", value: [{ identity: "b1", path: "D:\\b1" }] }],
      },
    ]);
    expect(JSON.stringify(input)).toBe(snapshot);
  });

  it("非法、空 id 或 falsy 脏项不合并且保留为非法 id 条目，避免吞掉上游校验错误", () => {
    const input = [
      { id: null, name: "空A", serverPathArr: [] },
      { id: 0, name: "零B", serverPathArr: [] },
      null,
    ] as unknown as SelectServerType[];

    const merged = mergeDuplicateServerArr(input);

    expect(merged).toEqual([
      { id: null, name: "空A", serverPathArr: [] },
      { id: 0, name: "零B", serverPathArr: [] },
      { id: null, name: null, serverPathArr: [] },
    ]);
  });

  it("空输入返回空数组", () => {
    expect(mergeDuplicateServerArr(null)).toEqual([]);
    expect(mergeDuplicateServerArr(undefined)).toEqual([]);
    expect(mergeDuplicateServerArr([])).toEqual([]);
  });
});

describe("normalizeConfigItemsServers", () => {
  it("合并 4 个多路径服务模块的 serverArr 并去重 serverIds，不改动 wpfClient", () => {
    const wpfArr: SelectServerType[] = [
      { id: 9, name: "Wpf", serverPathArr: [{ label: "", value: [{ identity: "", path: "D:/wpf" }] }] },
    ];
    const configItems = {
      webApiHost: {
        clientPath: "D:/api",
        serverPath: "",
        serverIds: [1, 1, 2, 1],
        serverArr: [
          { id: 1, name: "S1", serverPathArr: [{ label: "", value: [{ identity: "a", path: "D:/1" }] }] },
          { id: 1, name: "S1", serverPathArr: [{ label: "", value: [{ identity: "b", path: "D:/2" }] }] },
          { id: 2, name: "S2", serverPathArr: [{ label: "", value: [{ identity: "c", path: "D:/3" }] }] },
        ],
      },
      scheduleServer: { clientPath: "", serverPath: "", serverIds: [3, 3], serverArr: [] },
      webClient: { clientPath: "", serverPath: "", serverIds: [], serverArr: [] },
      spcMonitor: { clientPath: "", serverPath: "", serverIds: [], serverArr: [] },
      wpfClient: { clientPath: "D:/wpf", serverPath: "D:/wpf", serverIds: [9], serverArr: wpfArr },
    } as unknown as ConfigItemsType;

    normalizeConfigItemsServers(configItems);

    expect(configItems.webApiHost.serverIds).toEqual([1, 2]);
    expect(configItems.webApiHost.serverArr).toHaveLength(2);
    expect(configItems.webApiHost.serverArr[0].serverPathArr).toHaveLength(2);
    expect(configItems.scheduleServer.serverIds).toEqual([3]);
    expect(configItems.wpfClient.serverArr).toBe(wpfArr);
    expect(() => normalizeConfigItemsServers(null)).not.toThrow();
  });
});
