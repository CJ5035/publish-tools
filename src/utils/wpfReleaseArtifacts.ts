import { workspaceInvoke } from "@/utils/workspaceLease";
import { useDeployTask } from "@/composables/useDeployTask";
import type { PublishContext } from "@/composables/publishFlowSupport";
import { removeSlash } from "@/utils/other";
import { uploadServerFilesWithRetry } from "@/utils/uploadServerFilesWithRetry";
import type { ArchivedFile, PromotionResult, PruneReport, RunInfo, StagedFile } from "@/types/wpfRelease";

export const wpfArchiveFile = (args: {
  workspaceOperationId?: string;
  archiveRoot: string;
  projectName: string;
  environment: number;
  serverId: number;
  remotePath: string;
  runId: string;
  role: "previous" | "candidate";
  sourcePath: string;
  fileName: string;
}) => workspaceInvoke<ArchivedFile>(args.workspaceOperationId, "wpf_archive_file", args);

export const wpfFinishArchiveRun = (args: {
  workspaceOperationId?: string;
  archiveRoot: string;
  serverId: number;
  runId: string;
  status: "inProgress" | "success" | "failed" | "needsAttention";
  recoveryPaths?: string[];
}) => workspaceInvoke<RunInfo>(args.workspaceOperationId, "wpf_finish_archive_run", args);

export const wpfPinArchiveRun = (args: {
  workspaceOperationId?: string;
  archiveRoot: string;
  serverId: number;
  runId: string;
  pinned: boolean;
}) => workspaceInvoke<RunInfo>(args.workspaceOperationId, "wpf_pin_archive_run", args);

export const wpfPruneArchive = (archiveRoot: string, operationId?: string) =>
  workspaceInvoke<PruneReport>(operationId, "wpf_prune_archive", { archiveRoot });

export const wpfListArchiveRuns = (archiveRoot: string, serverId: number, operationId?: string) =>
  workspaceInvoke<RunInfo[]>(operationId, "wpf_list_archive_runs", { archiveRoot, serverId });

export const notifyWpfArchiveReady = (ctx: PublishContext, info: RunInfo) => {
  try {
    ctx.onWpfArchiveReady?.({
      ...info,
      files: info.files.map((file) => ({ ...file })),
      recoveryPaths: [...info.recoveryPaths],
    });
  } catch (error) {
    ctx.logger.print(`更新 WpfClient 归档页面状态失败：${String(error)}`, "log-warning");
  }
};

export const wpfVerifyPromote = (args: {
  workspaceOperationId?: string;
  server: string;
  username: string;
  password: string;
  runId: string;
  files: StagedFile[];
}) => workspaceInvoke<PromotionResult>(args.workspaceOperationId, "wpf_verify_promote", args);

export async function prepareWpfReleaseArchive(
  ctx: PublishContext,
  serverId: number,
  tempPublishDir: string,
  remotePath: string,
  zipNames: string[]
): Promise<RunInfo> {
  const archiveRoot = `${removeSlash(ctx.assemblyOutPath)}/release-archive/WpfClient`;
  const runId = ctx.deployRecorder?.runId ?? useDeployTask().genRunId();
  if (!/^[A-Za-z0-9_-]+$/.test(runId)) throw new Error("发布批次号格式无效");
  const targetPath = removeSlash(remotePath);

  const existing = await wpfListArchiveRuns(archiveRoot, serverId, ctx.workspaceOperationId);
  if (existing.code !== 0) throw new Error(`读取 WpfClient 归档批次失败：${String(existing.data)}`);
  const interrupted = existing.data.find((run) =>
    removeSlash(run.remotePath) === targetPath && (run.status === "inProgress" || run.status === "needsAttention")
  );
  if (interrupted) {
    throw new Error(
      `目标服务器存在未完成的 WpfClient 批次 ${interrupted.runId}（${interrupted.status}），归档目录：${interrupted.archiveDir}，恢复路径：${interrupted.recoveryPaths.join("、") || "请检查远程发布锁"}`
    );
  }
  if (existing.data.some((run) => run.runId === runId)) {
    throw new Error(`WpfClient 发布批次号已存在：${runId}`);
  }

  const prune = await wpfPruneArchive(archiveRoot, ctx.workspaceOperationId);
  if (prune.code !== 0) {
    ctx.logger.print(`WpfClient 归档清理失败（继续发布前检查空间）：${String(prune.data)}`, "log-warning");
  } else {
    for (const warning of prune.data.warnings) {
      ctx.logger.print(`WpfClient 归档清理警告：${warning}`, "log-warning");
    }
  }

  const fileNames = [...new Set(["Manifest.xml", ...zipNames])];
  const archived: ArchivedFile[] = [];
  try {
    for (const fileName of fileNames) {
      const remoteFilePath = `${targetPath}/${fileName}`;
      const archiveResult = await wpfArchiveFile({ workspaceOperationId: ctx.workspaceOperationId,
        archiveRoot,
        projectName: ctx.projectName,
        environment: ctx.environment,
        serverId,
        remotePath: remoteFilePath,
        runId,
        role: "previous",
        sourcePath: `${removeSlash(tempPublishDir)}/${fileName}`,
        fileName,
      });
      if (archiveResult.code !== 0 || !archiveResult.data) {
        throw new Error(`归档旧文件 ${fileName} 失败：${String(archiveResult.data)}`);
      }
      archived.push(archiveResult.data);
    }
    const runs = await wpfListArchiveRuns(archiveRoot, serverId, ctx.workspaceOperationId);
    if (runs.code !== 0) throw new Error(`读取归档批次元数据失败：${String(runs.data)}`);
    const runInfo = runs.data.find((run) => run.runId === runId);
    if (!runInfo || runInfo.files.length !== archived.length) {
      throw new Error(`归档批次 ${runId} 元数据不完整`);
    }
    notifyWpfArchiveReady(ctx, runInfo);
    return runInfo;
  } catch (error) {
    if (archived.length > 0) {
      const finish = await wpfFinishArchiveRun({ workspaceOperationId: ctx.workspaceOperationId, archiveRoot, serverId, runId, status: "failed" });
      if (finish.code === 0 && finish.data) notifyWpfArchiveReady(ctx, finish.data);
    }
    throw error;
  }
}

export async function commitWpfRelease(
  ctx: PublishContext,
  runInfo: RunInfo,
  connection: { server: string; username: string; password: string }
): Promise<PromotionResult> {
  const archiveRoot = `${removeSlash(ctx.assemblyOutPath)}/release-archive/WpfClient`;
  const redactCredentials = (text: string) =>
    [connection.username, connection.password]
      .filter((secret) => secret.length > 0)
      .reduce((safeText, secret) => safeText.split(secret).join("[已隐藏]"), text);
  const runs = await wpfListArchiveRuns(archiveRoot, runInfo.serverId, ctx.workspaceOperationId);
  const currentRun = runs.code === 0 ? runs.data.find((run) => run.runId === runInfo.runId) : undefined;
  const files = currentRun?.files ?? runInfo.files;
  const candidates = files.filter((file) => file.role === "candidate").sort((left, right) => Number(left.fileName === "Manifest.xml") - Number(right.fileName === "Manifest.xml"));
  const livePaths = candidates.map((file) => file.remotePath);
  const stagedPaths = candidates.map((file) => `${file.remotePath}.uploading.${runInfo.runId}`);
  const rollbackPaths = candidates.map((file) => `${file.remotePath}.rollback.${runInfo.runId}`);
  const failedPaths = candidates.map((file) => `${file.remotePath}.failed.${runInfo.runId}`);
  const unchanged = (message: string): PromotionResult => ({
    status: "unchanged",
    message: redactCredentials(message),
    lockPath: "",
    livePaths,
    stagedPaths,
    rollbackPaths,
    failedPaths,
    recoveryPaths: [],
    warnings: [],
  });
  const finishArchive = async (result: PromotionResult, status: "success" | "failed" | "needsAttention") => {
    const finish = await wpfFinishArchiveRun({ workspaceOperationId: ctx.workspaceOperationId,
      archiveRoot,
      serverId: runInfo.serverId,
      runId: runInfo.runId,
      status,
      recoveryPaths: result.recoveryPaths,
    });
    if (finish.code !== 0) {
      ctx.logger.print(`WpfClient 归档状态保存失败：${redactCredentials(String(finish.data))}`, "log-error");
      result.status = "needsAttention";
      result.message = redactCredentials(`${result.message}；归档批次状态保存失败：${String(finish.data)}`);
      result.recoveryPaths = [...new Set([...result.recoveryPaths, runInfo.archiveDir])];
      runInfo.status = "needsAttention";
      runInfo.recoveryPaths = result.recoveryPaths;
    } else if (finish.data) {
      Object.assign(runInfo, finish.data);
    }
    result.message = redactCredentials(result.message);
    result.recoveryPaths = result.recoveryPaths.map(redactCredentials);
    runInfo.recoveryPaths = [...result.recoveryPaths];
    notifyWpfArchiveReady(ctx, runInfo);
    return result;
  };
  const logScheduledResult = (result: PromotionResult) => {
    if (ctx.isScheduled || ctx.isMcp) {
      ctx.logger.print(
        redactCredentials(`WpfClient 发布批次：归档目录=${runInfo.archiveDir}；远程目标=${runInfo.remotePath}；批次=${runInfo.runId}；状态=${result.status}；原因=${result.message}${result.recoveryPaths.length ? `；恢复路径=${result.recoveryPaths.join("、")}` : ""}`),
        result.status === "success" ? "log-success" : "log-error"
      );
    }
    return result;
  };
  const finishAndLog = async (result: PromotionResult, status: "success" | "failed" | "needsAttention") =>
    logScheduledResult(await finishArchive(result, status));
  if (runs.code !== 0) {
    return finishAndLog(unchanged(`读取 WpfClient 归档批次失败：${String(runs.data)}`), "failed");
  }
  if (!currentRun) {
    const result = unchanged(`找不到 WpfClient 归档批次：${runInfo.runId}`);
    result.status = "needsAttention";
    result.recoveryPaths = [runInfo.archiveDir];
    return finishAndLog(result, "needsAttention");
  }
  if (currentRun.status !== "inProgress") {
    return logScheduledResult(unchanged(`WpfClient 归档批次不存在或已结束：${runInfo.runId}`));
  }
  if (candidates.length < 2 || candidates.filter((file) => file.fileName === "Manifest.xml").length !== 1) {
    return finishAndLog(unchanged("WpfClient 候选归档必须包含 ZIP 文件和 Manifest.xml"), "failed");
  }

  const previousByRemotePath = new Map(
    files.filter((file) => file.role === "previous").map((file) => [file.remotePath, file])
  );
  const stagedFiles: StagedFile[] = [];
  for (const candidate of candidates) {
    const stagedPath = `${candidate.remotePath}.uploading.${runInfo.runId}`;
    const upload = await uploadServerFilesWithRetry(
      {
        workspaceOperationId: ctx.workspaceOperationId,
        localPaths: [candidate.path],
        remotePaths: [stagedPath],
        username: connection.username,
        password: connection.password,
        server: connection.server,
      },
      {
        onRetry: (attempt, maxRetries, error) => {
          ctx.logger.print(redactCredentials(`WpfClient 暂存文件上传失败，${attempt}/${maxRetries}：${String(error)}`), "log-warning");
        },
      }
    );
    if (upload.code !== 0) {
      return finishAndLog(
        unchanged(`暂存文件上传失败 ${candidate.fileName}（正式文件未动）：${String(upload.data)}`),
        "failed"
      );
    }
    stagedFiles.push({
      stagedPath,
      remotePath: candidate.remotePath,
      sha256: candidate.sha256,
      previousSha256: previousByRemotePath.get(candidate.remotePath)?.sha256 ?? null,
      isManifest: candidate.fileName === "Manifest.xml",
    });
  }

  const promotion = await wpfVerifyPromote({ workspaceOperationId: ctx.workspaceOperationId,
    server: connection.server,
    username: connection.username,
    password: connection.password,
    runId: runInfo.runId,
    files: stagedFiles,
  });
  if (promotion.code !== 0 || !promotion.data) {
    return finishAndLog(
      unchanged(`远程校验/切换命令失败（正式文件未动）：${String(promotion.data)}`),
      "failed"
    );
  }
  const result = promotion.data;
  const archiveStatus = result.status === "success"
    ? "success"
    : result.status === "needsAttention"
      || (result.status === "unchanged" && result.recoveryPaths.includes(result.lockPath))
      ? "needsAttention"
      : "failed";
  await finishArchive(result, archiveStatus);
  if (result.status === "success") {
    const prune = await wpfPruneArchive(archiveRoot, ctx.workspaceOperationId);
    if (prune.code !== 0) {
      result.warnings.push(`归档清理失败：${String(prune.data)}`);
    } else {
      result.warnings.push(...prune.data.warnings);
    }
  }
  return logScheduledResult(result);
}
