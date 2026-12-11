import { workspaceInvoke } from "@/utils/workspaceLease";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { cmdInvoke } from "@/utils/command";
import { getRetryArgs, isIncrementalUploadEnabled, isSettingsLoadFailed } from "@/utils/publishSettings";
import type { PublishSignal } from "@/composables/publishFlowSupport";

export const UPLOAD_CANCELLED_HINT = "上传已取消";

export interface SyncDirArgs {
  workspaceOperationId?: string;
  localDir: string;
  remoteDir: string;
  username: string;
  password: string;
  server: string;
  tabId?: string;
  force?: boolean;
}

export interface SyncDirOptions {
  signal: PublishSignal;
  waitIfPaused?: () => Promise<void>;
  onProgress?: (payload: UploadProgressPayloadType) => void;
  onRetry?: (attempt: number, maxRetries: number, intervalSecs: number, error: unknown) => void;
}

let tabSeq = 0;

async function sleepInterruptible(ms: number, signal: PublishSignal): Promise<void> {
  if (ms <= 0) return;
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (signal.stopped) throw new Error("PUBLISH_STOPPED");
    const remain = deadline - Date.now();
    if (remain <= 0) break;
    await new Promise((resolve) => setTimeout(resolve, Math.min(remain, 100)));
  }
}

/**
 * 封装目录同步上传：监听进度事件（按 attempt tabId 隔离）、轮询暂停/停止信号联动取消、
 * 并对非取消类传输错误按全局配置执行可中断重试。
 */
export async function syncDirWithRetry(
  args: SyncDirArgs,
  options: SyncDirOptions
): Promise<DataResultType<UploadSyncResultType>> {
  const retryArgs = getRetryArgs("upload");
  let maxRetries = retryArgs.retry_count;
  let intervalSecs = retryArgs.retry_interval_secs;
  if (!Number.isInteger(maxRetries) || maxRetries < 1 || maxRetries > 100) {
    maxRetries = 10;
  }
  if (!Number.isInteger(intervalSecs) || intervalSecs < 0) {
    intervalSecs = 3;
  }
  if (isSettingsLoadFailed()) {
    console.warn("syncDirWithRetry: 发布设置加载失败，上传重试使用默认 10/3s");
  }

  const intervalMs = intervalSecs * 1000;
  const force = args.force ?? !isIncrementalUploadEnabled();
  const baseTabId = args.tabId ?? `sync_${Date.now()}_${++tabSeq}`;

  let currentTabId: string | null = null;
  let sentCancelForAttempt = false;

  const unlisten: UnlistenFn = await listen<UploadProgressPayloadType>(
    "publish://upload-progress",
    (event) => {
      if (currentTabId && event.payload?.tabId === currentTabId) {
        options.onProgress?.(event.payload);
      }
    }
  );

  // 轮询信号变化并在有在途上传时按当前 tabId 通知 Rust 侧中断传输
  const signalWatcher = setInterval(() => {
    if (!currentTabId) return;
    const shouldCancel =
      options.signal.stopped || (options.signal.paused && Boolean(options.waitIfPaused));
    if (shouldCancel && !sentCancelForAttempt) {
      sentCancelForAttempt = true;
      void cmdInvoke("cancel_sync_upload", { tabId: currentTabId });
    }
  }, 150);

  try {
    let attempt = 0;
    while (true) {
      if (options.signal.stopped) throw new Error("PUBLISH_STOPPED");
      if (options.signal.paused && options.waitIfPaused) {
        await options.waitIfPaused();
      }

      const attemptTabId = `${baseTabId}_a${attempt}_${++tabSeq}`;
      currentTabId = attemptTabId;
      sentCancelForAttempt = false;

      let result: DataResultType<UploadSyncResultType>;
      try {
        result = await workspaceInvoke<UploadSyncResultType>(args.workspaceOperationId, "sync_dir_to_server", {
          localDir: args.localDir,
          remoteDir: args.remoteDir,
          username: args.username,
          password: args.password,
          server: args.server,
          tabId: attemptTabId,
          force,
        });
      } finally {
        currentTabId = null;
      }

      if (result.code === 0) return result;

      const errText = String(result.data ?? result.msg ?? "");
      if (errText.includes(UPLOAD_CANCELLED_HINT)) {
        if (options.signal.stopped) throw new Error("PUBLISH_STOPPED");
        if (options.signal.paused && options.waitIfPaused) {
          await options.waitIfPaused();
          continue;
        }
        // 暂停后用户迅速点击恢复导致 Rust 稍晚返回取消：无缝续传；否则按普通失败返回避免死循环
        if (sentCancelForAttempt && !options.signal.paused) {
          continue;
        }
        return result;
      }

      attempt++;
      if (attempt >= maxRetries) return result;
      options.onRetry?.(attempt, maxRetries, intervalSecs, result.data);
      await sleepInterruptible(intervalMs, options.signal);
    }
  } finally {
    currentTabId = null;
    clearInterval(signalWatcher);
    unlisten();
  }
}
