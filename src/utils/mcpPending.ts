import { cmdInvoke } from "@/utils/command";

// A transport error does not say whether Rust received the original result.
// A normal false response means there is no outstanding receiver.
export async function returnMcpResult(result: {requestId: string; success: boolean; message: string; code: number | null}) {
  while ((await cmdInvoke<boolean>("mcp_action_result", result)).code !== 0) {
    await new Promise(resolve => setTimeout(resolve, 2000));
  }
}

export async function claimMcpAction(payload: Record<string, any>) {
  const result = await cmdInvoke<boolean>("claim_mcp_action", {
    requestId: payload.request_id, jobId: payload.job_id, action: payload.action,
  });
  if (result.code !== 0) {
    await returnMcpResult({ requestId: payload.request_id, success: false, message: "认领确认失败，未开始执行", code: 2 });
    return false;
  }
  return result.data === true;
}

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
