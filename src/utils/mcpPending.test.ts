import { describe, it, expect, beforeEach } from "vitest";
import { setPendingMcpAction, takePendingMcpAction, getLastErrorLog, getRestoreResultMessage } from "./mcpPending";

describe("mcpPending", () => {
  beforeEach(() => {
    takePendingMcpAction();
  });

  it("不匹配谓词时保留暂存动作，不被另一页面误取", () => {
    setPendingMcpAction({ request_id: "r1", action: "oneClickPublish" });
    expect(takePendingMcpAction((p) => p.action === "restoreBackup")).toBeNull();
    const taken = takePendingMcpAction((p) => p.action !== "restoreBackup");
    expect(taken?.request_id).toBe("r1");
    expect(takePendingMcpAction()).toBeNull();
  });

  it("getLastErrorLog / getRestoreResultMessage 失败时提取最后一条错误日志并支持兜底文案", () => {
    const logs = [
      { type: "log-info", content: { value: "开始还原" } },
      { type: "log-error", content: { value: "服务关闭失败" } },
      { type: "log-error", content: { value: "文件复制失败：Foo.dll" } },
    ] as LogPrintType[];
    expect(getLastErrorLog(logs, "执行失败")).toBe("文件复制失败：Foo.dll");
    expect(getLastErrorLog([], "执行失败")).toBe("执行失败");
    expect(getRestoreResultMessage(logs, true)).toBe("还原成功");
    expect(getRestoreResultMessage(logs, false)).toBe("文件复制失败：Foo.dll");
  });
});
