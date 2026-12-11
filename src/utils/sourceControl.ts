import { withWorkspaceLease, workspaceInvoke, workspaceScope, type WorkspaceOwner } from "@/utils/workspaceLease";
import { safeJsonParse } from "@/utils/safeJsonParse";
import { useTfsDb } from "@/database/teamFoundationServer/index";
import { useGitDb } from "@/database/git/index";

export type PullLatestLogType = "log-info" | "log-warning" | "log-error" | "log-success";
export type PullLatestOptions = { workspaceOperationId?: string; workspaceOwner?: WorkspaceOwner; log: (content: string, type?: PullLatestLogType) => void };
export type PullLatestData = { skipped: boolean };

const TFS_CONFLICT_KEYWORDS = ["冲突", "Conflict"];

export function isPullLatestEnabled(configItems?: ConfigItemsType | null): boolean {
  if (!configItems) return true;
  return configItems.isPullLatest !== 0;
}

export function extractConflictLines(output: string): string[] {
  return output
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => TFS_CONFLICT_KEYWORDS.some((kw) => line.includes(kw)));
}

export async function pullLatestCode(
  appconfigData: RowAppconfigType,
  options: PullLatestOptions
): Promise<DataResultType<PullLatestData>> {
  const dllMode = appconfigData.dllMode;
  if (dllMode !== "TFS" && dllMode !== "Git") {
    options.log("当前配置未使用 TFS/Git，跳过获取最新代码.", "log-warning");
    return { code: 0, msg: "未使用源码管理", data: { skipped: true } };
  }
  if (!appconfigData.dllModeValue) {
    options.log("当前配置缺少 TFS/Git 信息，跳过获取最新代码.", "log-warning");
    return { code: 0, msg: "缺少源码管理信息", data: { skipped: true } };
  }

  const parsed = safeJsonParse<{ id?: number | string } | null>(appconfigData.dllModeValue, null);
  if (!parsed) {
    options.log("解析[获取dll方式]配置失败.", "log-error");
    return { code: 1, msg: "解析配置失败", data: { skipped: false } };
  }
  const sourceId = Number(parsed.id);
  if (!sourceId) {
    options.log("未选择具体的 TFS/Git 条目，跳过获取最新代码.", "log-warning");
    return { code: 0, msg: "未选择条目", data: { skipped: true } };
  }

  if (dllMode === "TFS") {
    const res = await useTfsDb().getTfsById(sourceId);
    const tfs = res.code === 0 ? res.data.data : null;
    if (!tfs?.tfvcPath || !tfs?.tfsLocalPath) {
      options.log("TFS 配置缺少 TFVC 工具路径或本地根目录.", "log-error");
      return { code: 1, msg: "TFS 配置不完整", data: { skipped: false } };
    }
    return withWorkspaceLease(workspaceScope(tfs.tfsLocalPath, "write"), options.workspaceOperationId, async (operationId) => {
      options.log(`正在获取最新代码（TFS：${tfs.tfsName}，${tfs.tfsLocalPath}）…`);
      const getRes = await workspaceInvoke<string>(operationId, "execute_local_command", {
        command: tfs.tfvcPath,
        args: ["get", tfs.tfsLocalPath, "/recursive", "/noprompt"],
        retryCount: 1,
      });
      const output = String(getRes.data ?? "");
      const conflicts = extractConflictLines(output);
      if (conflicts.length > 0) {
        options.log(`冲突项：\n${conflicts.slice(0, 50).join("\n")}`, "log-error");
        options.log("获取最新代码存在冲突，已停止，请解决冲突后重试.", "log-error");
        return { code: 1, msg: "存在冲突", data: { skipped: false } };
      }
      if (getRes.code !== 0) {
        options.log(`获取最新代码失败：${output}`, "log-error");
        return { code: 1, msg: "获取最新代码失败", data: { skipped: false } };
      }
      options.log("获取最新代码完成.", "log-success");
      return { code: 0, msg: "ok", data: { skipped: false } };
    }, options.workspaceOwner);
  }

  const gitRes = await useGitDb().getGitById(sourceId);
  const git = gitRes.code === 0 ? gitRes.data.data : null;
  if (!git?.gitPath || !git?.gitRepository) {
    options.log("Git 配置缺少 Git 工具路径或本地仓库路径.", "log-error");
    return { code: 1, msg: "Git 配置不完整", data: { skipped: false } };
  }
  return withWorkspaceLease(workspaceScope(git.gitRepository, "write"), options.workspaceOperationId, async (operationId) => {
    const branchName = String(git.branchName || "").trim();
    const branchRes = await workspaceInvoke<string>(operationId, "execute_local_command_with_working_dir", {
      command: git.gitPath,
      args: ["rev-parse", "--abbrev-ref", "HEAD"],
      workingDir: git.gitRepository,
      retryCount: 1,
    });
    if (branchRes.code !== 0) {
      options.log(`查询当前 Git 分支失败：${String(branchRes.data ?? "")}`, "log-error");
      return { code: 1, msg: "查询当前 Git 分支失败", data: { skipped: false } };
    }
    const currentBranch = String(branchRes.data ?? "").trim();
    if (branchName && currentBranch !== branchName) {
      options.log(
        `当前分支[${currentBranch}]与配置分支[${branchName}]不一致，已跳过获取最新代码；请切换分支后重试.`,
        "log-warning"
      );
      return { code: 0, msg: "Git 分支不一致，已跳过", data: { skipped: true } };
    }
    options.log(`正在获取最新代码（Git：${git.gitName}，分支：${currentBranch}）…`);
    const pullRes = await workspaceInvoke<string>(operationId, "execute_local_command_with_working_dir", {
      command: git.gitPath,
      args: ["pull", "--ff-only"],
      workingDir: git.gitRepository,
      retryCount: 1,
    });
    if (pullRes.code !== 0) {
      const diffRes = await workspaceInvoke<string>(operationId, "execute_local_command_with_working_dir", {
        command: git.gitPath,
        args: ["diff", "--name-only", "--diff-filter=U"],
        workingDir: git.gitRepository,
        retryCount: 1,
      });
      const conflictText = String(diffRes.data ?? "").trim();
      if (conflictText) options.log(`冲突项：\n${conflictText}`, "log-error");
      options.log(`获取最新代码失败：${String(pullRes.data ?? "")}`, "log-error");
      return { code: 1, msg: "Git 拉取失败", data: { skipped: false } };
    }
    options.log("获取最新代码完成.", "log-success");
    return { code: 0, msg: "ok", data: { skipped: false } };
  }, options.workspaceOwner);
}
