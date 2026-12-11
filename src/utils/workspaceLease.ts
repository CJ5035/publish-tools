import { cmdInvoke } from "@/utils/command";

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
