/** 远程备份复制命令的结果标记：区分「已复制 / 复制失败 / 源文件不存在被跳过」 */
export const REMOTE_COPY_MARKERS = {
  copied: "__BACKUP_COPIED__",
  failed: "__BACKUP_FAILED__",
  skipped: "__BACKUP_SKIPPED__",
} as const;

export type RemoteCopyResult = "copied" | "failed" | "skipped";

/**
 * 生成远程备份/还原的复制命令
 * @description 源文件不存在时输出跳过标记并正常退出。直接使用 `[ -e ] && cp` 时，
 * 源缺失会让整条命令以非零退出码结束，进而被判定为备份失败并中断发布流程。
 * @param osName 服务器系统名称（displayOs 的返回值）
 * @param sourcePath 远程源文件路径
 * @param destinationPath 远程目标文件路径
 * @param winDirDestination Windows 下的目录目标；传入时改用 xcopy 复制到该目录，源可以是目录
 * @param preserveAttributes Linux 下是否用 cp -p 保留源文件属性（备份用 true，还原用 false）
 */
export function buildRemoteBackupCopyCommand(
  osName: string,
  sourcePath: string,
  destinationPath: string,
  winDirDestination: string | null = null,
  preserveAttributes: boolean = true
): string {
  const { copied, failed, skipped } = REMOTE_COPY_MARKERS;

  if (osName === "Windows") {
    // 先转换路径斜杠再拼装命令，避免 copy/xcopy 的 /Y 等参数被一并替换
    const src = sourcePath.replace(/\//g, "\\");
    const winDir = winDirDestination
      ? winDirDestination.replace(/[\\/]+$/, "").replace(/\//g, "\\")
      : null;
    const copyCmd = winDir
      ? `xcopy /Y /K "${src}" "${winDir}\\"`
      : `copy "${src}" "${destinationPath.replace(/\//g, "\\")}" /Y`;
    return `if exist "${src}" (${copyCmd} >nul 2>&1 && echo ${copied} || echo ${failed}) else (echo ${skipped})`;
  }

  // Linux：存在才复制，缺失时输出跳过标记，不产生失败退出码
  const copyCmd = preserveAttributes ? "cp -p" : "cp";
  return `if [ -e "${sourcePath}" ]; then if ${copyCmd} "${sourcePath}" "${destinationPath}"; then echo ${copied}; else echo ${failed}; fi; else echo ${skipped}; fi`;
}

/**
 * 解析远程备份复制命令的输出标记
 * @description 未匹配到标记时按失败处理，避免异常输出被误判为备份成功
 * @param output 远程命令的标准输出
 */
export function parseRemoteBackupCopyResult(output: unknown): RemoteCopyResult {
  const text = typeof output === "string" ? output : String(output ?? "");
  if (text.includes(REMOTE_COPY_MARKERS.failed)) return "failed";
  if (text.includes(REMOTE_COPY_MARKERS.skipped)) return "skipped";
  if (text.includes(REMOTE_COPY_MARKERS.copied)) return "copied";
  return "failed";
}

/**
 * 生成备份跳过摘要
 * @param skippedFiles 远程不存在而被跳过的文件名
 */
export function formatBackupSkipMessage(skippedFiles?: string[] | null): string {
  if (!skippedFiles || skippedFiles.length < 1) return "";
  return `跳过 ${skippedFiles.length} 个远程不存在的文件：${skippedFiles.join("、")}`;
}

/**
 * 生成跳过的文件明细（首行为数量，其后每个文件一行）
 * @param skippedFiles 被跳过的文件名（带后缀）
 * @param label 跳过原因说明，如「远程不存在」「备份中不存在」
 */
export function formatSkippedFileLines(
  skippedFiles?: string[] | null,
  label: string = "远程不存在"
): string[] {
  if (!skippedFiles || skippedFiles.length < 1) return [];
  return [
    `跳过 ${skippedFiles.length} 个${label}的文件：`,
    ...skippedFiles.map((fileName) => `　　- ${fileName}`),
  ];
}
