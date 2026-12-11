import { describe, it, expect, vi, beforeEach } from "vitest";

const { cmdInvokeMock, getTfsByIdMock, getGitByIdMock } = vi.hoisted(() => ({
  cmdInvokeMock: vi.fn(),
  getTfsByIdMock: vi.fn(),
  getGitByIdMock: vi.fn(),
}));

const leaseReply = vi.hoisted(() => vi.fn());
vi.mock("@/utils/command", () => ({
  cmdInvoke: (command: string, args: unknown) =>
    command.startsWith("workspace_") ? leaseReply(command, args) : cmdInvokeMock(command, args),
}));
vi.mock("@/database/teamFoundationServer/index", () => ({ useTfsDb: () => ({ getTfsById: getTfsByIdMock }) }));
vi.mock("@/database/git/index", () => ({ useGitDb: () => ({ getGitById: getGitByIdMock }) }));

import { pullLatestCode, isPullLatestEnabled } from "./sourceControl";

describe("sourceControl", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    leaseReply.mockImplementation(async (command: string) => ({
      code: 0, data: command === "workspace_acquire" ? "00000000-0000-4000-8000-000000000001" : null,
    }));
  });

  it("Git 工作区冲突时没有启动分支检查或拉取", async () => {
    getGitByIdMock.mockResolvedValueOnce({ code: 0, data: { data: { gitPath: "git", gitRepository: "D:/repo" } } });
    leaseReply.mockResolvedValueOnce({ code: -1, data: "WorkspaceBusy: D:/repo" });
    await expect(pullLatestCode({ dllMode: "Git", dllModeValue: '{"id":1}' } as RowAppconfigType,
      { log: vi.fn() })).rejects.toThrow("WorkspaceBusy");
    expect(cmdInvokeMock).not.toHaveBeenCalled();
  });

  it("isPullLatestEnabled 缺省按开启处理，为 0 时关闭", () => {
    expect(isPullLatestEnabled(null)).toBe(true);
    expect(isPullLatestEnabled({ isPullLatest: 0 } as ConfigItemsType)).toBe(false);
    expect(isPullLatestEnabled({ isPullLatest: 1 } as ConfigItemsType)).toBe(true);
  });

  it("非 TFS/Git 模式返回 skipped=true 且 code=0", async () => {
    const res = await pullLatestCode({ dllMode: "全部", dllModeValue: null } as RowAppconfigType, { log: vi.fn() });
    expect(res.code).toBe(0);
    expect(res.data.skipped).toBe(true);
  });

  it("TFS tf get 输出包含冲突行时返回 code=1 停止", async () => {
    getTfsByIdMock.mockResolvedValueOnce({
      code: 0,
      data: { data: { tfsName: "Main", tfvcPath: "tf.exe", tfsLocalPath: "D:\\src" } },
    });
    cmdInvokeMock.mockResolvedValueOnce({
      code: 0,
      data: "正在获取 Foo.cs\n冲突 D:\\src\\Bar.cs\n",
    });
    const logs: string[] = [];
    const res = await pullLatestCode(
      { dllMode: "TFS", dllModeValue: JSON.stringify({ id: 1 }) } as RowAppconfigType,
      { log: (m) => logs.push(m) }
    );
    expect(res.code).toBe(1);
    expect(logs.some((l) => l.includes("存在冲突"))).toBe(true);
  });

  it("Git 当前分支与配置分支不一致时警告跳过且不执行 pull", async () => {
    getGitByIdMock.mockResolvedValueOnce({
      code: 0,
      data: { data: { gitName: "Repo", gitPath: "git.exe", gitRepository: "D:\\repo", branchName: "release" } },
    });
    cmdInvokeMock.mockResolvedValueOnce({ code: 0, data: "feature/demo\n" });
    const logs: string[] = [];
    const res = await pullLatestCode(
      { dllMode: "Git", dllModeValue: JSON.stringify({ id: 2 }) } as RowAppconfigType,
      { log: (m) => logs.push(m) }
    );
    expect(res.code).toBe(0);
    expect(res.data.skipped).toBe(true);
    expect(cmdInvokeMock).toHaveBeenCalledTimes(1);
    expect(logs.some((l) => l.includes("不一致"))).toBe(true);
  });

  it("Git pull --ff-only 失败时补充列出未合并冲突文件并返回 code=1（均传 retryCount=1）", async () => {
    getGitByIdMock.mockResolvedValueOnce({
      code: 0,
      data: { data: { gitName: "Repo", gitPath: "git.exe", gitRepository: "D:\\repo", branchName: "master" } },
    });
    cmdInvokeMock
      .mockResolvedValueOnce({ code: 0, data: "master\n" })
      .mockResolvedValueOnce({ code: -1, data: "CONFLICT (content)" })
      .mockResolvedValueOnce({ code: 0, data: "src/A.cs\nsrc/B.cs\n" });
    const logs: string[] = [];
    const res = await pullLatestCode(
      { dllMode: "Git", dllModeValue: JSON.stringify({ id: 2 }) } as RowAppconfigType,
      { log: (m) => logs.push(m) }
    );
    expect(res.code).toBe(1);
    expect(logs.some((l) => l.includes("src/A.cs"))).toBe(true);
    expect(cmdInvokeMock.mock.calls[1][1]).toMatchObject({ retryCount: 1 });
  });
});
