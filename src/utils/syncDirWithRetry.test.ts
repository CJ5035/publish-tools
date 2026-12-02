import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";

const { cmdInvokeMock, listenMock, unlistenMock, isIncrementalUploadEnabledMock } = vi.hoisted(() => ({
  cmdInvokeMock: vi.fn(),
  listenMock: vi.fn(),
  unlistenMock: vi.fn(),
  isIncrementalUploadEnabledMock: vi.fn(() => true),
}));

vi.mock("@/utils/command", () => ({ cmdInvoke: cmdInvokeMock }));
vi.mock("@tauri-apps/api/event", () => ({ listen: listenMock }));
vi.mock("@/utils/publishSettings", () => ({
  getRetryArgs: () => ({ retry_count: 3, retry_interval_secs: 0 }),
  isIncrementalUploadEnabled: isIncrementalUploadEnabledMock,
  isSettingsLoadFailed: () => false,
}));

import { syncDirWithRetry } from "./syncDirWithRetry";

describe("syncDirWithRetry", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    listenMock.mockResolvedValue(unlistenMock);
    isIncrementalUploadEnabledMock.mockReturnValue(true);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("非取消错误按重试次数重传并最终成功", async () => {
    cmdInvokeMock
      .mockResolvedValueOnce({ code: -1, msg: "fail", data: "network glitch" })
      .mockResolvedValueOnce({
        code: 0,
        msg: "ok",
        data: { total: 5, uploaded: 2, skipped: 3, bytes: 100, scanMs: 10, transferMs: 20 },
      });

    const onRetry = vi.fn();
    const res = await syncDirWithRetry(
      { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22" },
      { signal: { stopped: false, paused: false, resumeResolve: null }, onRetry }
    );

    expect(res.code).toBe(0);
    expect(res.data.uploaded).toBe(2);
    expect(onRetry).toHaveBeenCalledTimes(1);
    expect(onRetry).toHaveBeenCalledWith(1, 3, 0, "network glitch");
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it("收到上传已取消且处于暂停时等待恢复后重传，不计入失败重试", async () => {
    const signal = { stopped: false, paused: false, resumeResolve: null as (() => void) | null };
    const onRetry = vi.fn();
    const waitIfPaused = vi.fn(async () => {
      signal.paused = false;
    });

    cmdInvokeMock
      .mockImplementationOnce(async () => {
        signal.paused = true;
        return { code: -1, msg: "cancel", data: "上传已取消" };
      })
      .mockResolvedValueOnce({
        code: 0,
        msg: "ok",
        data: { total: 5, uploaded: 1, skipped: 4, bytes: 50, scanMs: 5, transferMs: 10 },
      });

    const res = await syncDirWithRetry(
      { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22" },
      { signal, waitIfPaused, onRetry }
    );

    expect(res.code).toBe(0);
    expect(waitIfPaused).toHaveBeenCalledTimes(1);
    expect(onRetry).not.toHaveBeenCalled();
    expect(cmdInvokeMock).toHaveBeenCalledTimes(2);
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it("收到上传已取消且 signal.stopped=true 时直接抛出 PUBLISH_STOPPED", async () => {
    const signal = { stopped: false, paused: false, resumeResolve: null };
    cmdInvokeMock.mockImplementationOnce(async () => {
      signal.stopped = true;
      return { code: -1, msg: "cancel", data: "上传已取消" };
    });

    await expect(
      syncDirWithRetry(
        { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22" },
        { signal }
      )
    ).rejects.toThrow("PUBLISH_STOPPED");
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it("进度事件仅转发匹配当前尝试 tabId 的负载", async () => {
    const listenerHolder: { fn?: (event: { payload: UploadProgressPayloadType }) => void } = {};
    listenMock.mockImplementationOnce(
      async (_eventName: string, cb: (event: { payload: UploadProgressPayloadType }) => void) => {
        listenerHolder.fn = cb;
        return unlistenMock;
      }
    );
    cmdInvokeMock.mockImplementationOnce(async (_cmd: string, invokeArgs: { tabId: string }) => {
      listenerHolder.fn?.({
        payload: { tabId: "other_tab", current: 1, total: 10, uploaded: 1, skipped: 0, fileName: "X.dll" },
      });
      listenerHolder.fn?.({
        payload: { tabId: invokeArgs.tabId, current: 2, total: 5, uploaded: 1, skipped: 1, fileName: "A.dll" },
      });
      return {
        code: 0,
        msg: "ok",
        data: { total: 5, uploaded: 2, skipped: 3, bytes: 100, scanMs: 10, transferMs: 20 },
      };
    });

    const onProgress = vi.fn();
    await syncDirWithRetry(
      { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22" },
      { signal: { stopped: false, paused: false, resumeResolve: null }, onProgress }
    );

    expect(onProgress).toHaveBeenCalledTimes(1);
    expect(onProgress).toHaveBeenCalledWith(expect.objectContaining({ current: 2, fileName: "A.dll" }));
  });

  it("差异上传关闭时默认传递 force=true，且允许 args.force 显式覆盖", async () => {
    isIncrementalUploadEnabledMock.mockReturnValue(false);
    cmdInvokeMock.mockResolvedValue({
      code: 0,
      msg: "ok",
      data: { total: 1, uploaded: 1, skipped: 0, bytes: 10, scanMs: 1, transferMs: 2 },
    });

    await syncDirWithRetry(
      { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22" },
      { signal: { stopped: false, paused: false, resumeResolve: null } }
    );
    expect(cmdInvokeMock).toHaveBeenLastCalledWith(
      "sync_dir_to_server",
      expect.objectContaining({ force: true })
    );

    await syncDirWithRetry(
      { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22", force: false },
      { signal: { stopped: false, paused: false, resumeResolve: null } }
    );
    expect(cmdInvokeMock).toHaveBeenLastCalledWith(
      "sync_dir_to_server",
      expect.objectContaining({ force: false })
    );
  });

  it("在途上传触发暂停并迅速恢复时：向 Rust 发起按 tabId 取消且无缝继续下一轮重传", async () => {
    vi.useFakeTimers();
    const signal = { stopped: false, paused: false, resumeResolve: null };
    let resolveFirstUpload!: (val: DataResultType<UploadSyncResultType>) => void;
    let firstAttemptTabId = "";

    cmdInvokeMock.mockImplementation((cmd: string, invokeArgs: Record<string, unknown>) => {
      if (cmd === "sync_dir_to_server") {
        if (!firstAttemptTabId) {
          firstAttemptTabId = String(invokeArgs.tabId);
          return new Promise((resolve) => {
            resolveFirstUpload = resolve as (val: DataResultType<UploadSyncResultType>) => void;
          });
        }
        return Promise.resolve({
          code: 0,
          msg: "ok",
          data: { total: 3, uploaded: 3, skipped: 0, bytes: 30, scanMs: 2, transferMs: 5 },
        });
      }
      return Promise.resolve({ code: 0, msg: "ok", data: undefined });
    });

    const waitIfPaused = vi.fn(async () => {
      signal.paused = false;
    });

    const promise = syncDirWithRetry(
      { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22" },
      { signal, waitIfPaused }
    );

    await vi.advanceTimersByTimeAsync(10);
    signal.paused = true;
    await vi.advanceTimersByTimeAsync(160);

    expect(cmdInvokeMock).toHaveBeenCalledWith("cancel_sync_upload", { tabId: firstAttemptTabId });

    // 用户迅速恢复后 Rust 才返回取消结果
    signal.paused = false;
    resolveFirstUpload({
      code: -1,
      msg: "cancel",
      data: "上传已取消" as unknown as UploadSyncResultType,
    });

    const res = await promise;
    expect(res.code).toBe(0);
    expect(res.data.uploaded).toBe(3);
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it("未发过取消且信号未暂停/停止时收到上传已取消直接返回失败避免死循环", async () => {
    cmdInvokeMock.mockResolvedValueOnce({ code: -1, msg: "cancel", data: "上传已取消" });

    const res = await syncDirWithRetry(
      { localDir: "/a", remoteDir: "/b", username: "u", password: "p", server: "127.0.0.1:22" },
      { signal: { stopped: false, paused: false, resumeResolve: null } }
    );

    expect(res.code).toBe(-1);
    expect(cmdInvokeMock).toHaveBeenCalledTimes(1);
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });
});
