import { shallowRef } from "vue";
import { cmdInvoke } from "@/utils/command";

export type ShutdownReport = {
  epoch: string; revision: number; canCancel: boolean; queuedJobs: number;
  phase: "Running" | "ShuttingDown" | "Blocked" | "Finalizing" | "Exiting";
  intent: "exit" | "update" | null;
  runs: { runId: string; status: string; stage: string; cleanup: string; attentionCode?: string }[];
  dispatches: { kind: string; id: string; state: string; cancelRequested: boolean }[];
  operations: { operationId: string; ownerKind: string; ownerRef: string; steps: number; state: string; paths: string[] }[];
  blockers: { code: string; reference: string; message: string }[];
};
// Retain the cleanup callback across a tab close until its original operation settles.
export const pendingSelections = new Map<string, () => Promise<void>>();
export const shutdown = shallowRef<ShutdownReport>();
export function acceptReport(report: ShutdownReport) {
  if (shutdown.value && shutdown.value.revision >= report.revision) return false;
  const previous = shutdown.value;
  shutdown.value = report;
  if (report.phase === "ShuttingDown" && previous?.phase !== report.phase) {
    pendingSelections.forEach(retry => void retry());
  }
  return true;
}

export function matchesStop(target: {job_id?: unknown; request_id?: unknown} | null, job: unknown, request: string) {
  if (!target || (target.job_id == null && target.request_id == null)) return false;
  return (target.job_id == null || (job != null && String(target.job_id) === String(job)))
    && (target.request_id == null || target.request_id === request);
}

export type WorkspaceScope = { path: string; access: "read" | "write" };
export type WorkspaceOwner = { ownerKind: "publish" | "job" | "schedule" | "deploy" | "direct"; ownerRef: string };
export type WorkspaceOutcome = "completed" | "failed" | "uncertain";

const uncertain = new Set<string>();
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const manual: WorkspaceOwner = { ownerKind: "publish", ownerRef: "" };

function leaseError(result: DataResultType): Error {
  const detail = result.data;
  const message = typeof detail === "string" ? detail : detail?.message;
  return new Error(message || result.msg || "工作区服务未返回结果");
}

export async function acquireWorkspace(scopes: WorkspaceScope[], parentId?: string, owner: WorkspaceOwner = manual): Promise<string> {
  const result = await cmdInvoke<string>("workspace_acquire", { request: { ...owner, scopes, parentId } });
  if (result.code !== 0) throw leaseError(result);
  if (typeof result.data !== "string" || !uuid.test(result.data) || (parentId && result.data !== parentId)) {
    throw new Error("工作区服务未返回有效的操作编号");
  }
  return result.data;
}

export async function finishWorkspace(operationId: string, outcome: WorkspaceOutcome): Promise<void> {
  const result = await cmdInvoke("workspace_finish", {
    request: { operationId, outcome: uncertain.has(operationId) ? "uncertain" : outcome },
  });
  if (result.code !== 0) throw leaseError(result);
  uncertain.delete(operationId);
}

export async function withWorkspaceLease<T>(
  scopes: WorkspaceScope[],
  parentId: string | undefined,
  action: (operationId: string) => Promise<T>,
  owner: WorkspaceOwner = manual,
): Promise<T> {
  const operationId = parentId && scopes.length === 0 ? parentId : await acquireWorkspace(scopes, parentId, owner);
  let outcome: WorkspaceOutcome = "failed";
  try {
    const result = await action(operationId);
    const failed = result === false ||
      (typeof result === "object" && result !== null && "code" in result && result.code !== 0);
    outcome = failed ? "failed" : "completed";
    return result;
  } finally {
    if (!parentId) await finishWorkspace(operationId, outcome);
  }
}

export async function workspaceInvoke<T = any>(
  operationId: string | undefined,
  command: string,
  args?: Record<string, unknown>,
): Promise<DataResultType<T>> {
  if (!operationId) return cmdInvoke<T>(command, args);
  try {
    const result = await cmdInvoke<T>(command, { ...args, workspaceOperationId: operationId });
    if (result.code !== 0) {
      if (typeof result.data !== "string" || result.data.startsWith("WorkspaceOutcomeUncertain")) {
        uncertain.add(operationId);
      }
      if (typeof result.data === "string" && /^(WorkspaceBusy|ResourceBusy|WorkspaceScopeUnverified|WorkspaceUnavailable|WorkspaceOperationClosed)/.test(result.data)) {
        throw leaseError(result);
      }
    }
    return result;
  } catch (error) {
    if (!(error instanceof Error) || !/^(WorkspaceBusy|ResourceBusy|WorkspaceScopeUnverified|WorkspaceUnavailable|WorkspaceOperationClosed)/.test(error.message)) {
      uncertain.add(operationId);
    }
    throw error;
  }
}

export async function buildWorkspaceScopes(projectPaths: string[]): Promise<WorkspaceScope[]> {
  if (projectPaths.length === 0) return [];
  const result = await cmdInvoke<WorkspaceScope[]>("workspace_build_scopes", { request: { projectPaths } });
  if (result.code !== 0) throw leaseError(result);
  if (!Array.isArray(result.data) || result.data.some((scope) =>
    !scope || typeof scope.path !== "string" || !["read", "write"].includes(scope.access))) {
    throw new Error("无法解析构建工作区范围");
  }
  return result.data;
}

export function workspaceScope(path: string | null | undefined, access: WorkspaceScope["access"]): WorkspaceScope[] {
  return path?.trim() ? [{ path, access }] : [];
}
