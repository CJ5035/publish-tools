let pendingAction: Record<string, any> | null = null;

export function setPendingMcpAction(payload: Record<string, any>) {
  pendingAction = payload;
}

/**
 * 按归属条件取走暂存的 MCP 动作；不匹配则保持暂存，
 * 避免 keep-alive 的备份页与发布页互相抢答。
 */
export function takePendingMcpAction(match?: (payload: Record<string, any>) => boolean) {
  const payload = pendingAction;
  if (!payload) return null;
  if (match && !match(payload)) return null;
  pendingAction = null;
  return payload;
}

export function getLastErrorLog(logs: LogPrintType[], fallback: string): string {
  for (let i = logs.length - 1; i >= 0; i--) {
    if (logs[i].type === "log-error" && logs[i].content?.value) {
      return logs[i].content.value;
    }
  }
  return fallback;
}

export function getRestoreResultMessage(logs: LogPrintType[], success: boolean): string {
  if (success) return "还原成功";
  return getLastErrorLog(logs, "还原失败，请查看还原日志");
}
