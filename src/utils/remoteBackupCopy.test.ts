import { describe, it, expect } from "vitest";
import {
  REMOTE_COPY_MARKERS,
  buildRemoteBackupCopyCommand,
  parseRemoteBackupCopyResult,
  formatBackupSkipMessage,
  formatSkippedFileLines,
} from "./remoteBackupCopy";

describe("remote backup copy helpers", () => {
  it("Linux 备份命令默认保留属性并在缺失时输出跳过标记", () => {
    const cmd = buildRemoteBackupCopyCommand(
      "Linux",
      "/opt/app/Foo.dll",
      "/opt/bk/Foo.dll",
      null,
      true
    );
    expect(cmd).toContain('if [ -e "/opt/app/Foo.dll" ]');
    expect(cmd).toContain('cp -p "/opt/app/Foo.dll" "/opt/bk/Foo.dll"');
    expect(cmd).toContain(REMOTE_COPY_MARKERS.copied);
    expect(cmd).toContain(REMOTE_COPY_MARKERS.skipped);
    expect(cmd).toContain(REMOTE_COPY_MARKERS.failed);
  });

  it("Linux 还原命令（preserveAttributes=false）使用普通 cp", () => {
    const cmd = buildRemoteBackupCopyCommand(
      "Linux",
      "/opt/bk/Foo.dll",
      "/opt/app/Foo.dll",
      null,
      false
    );
    expect(cmd).toContain('cp "/opt/bk/Foo.dll" "/opt/app/Foo.dll"');
    expect(cmd).not.toContain("cp -p");
  });

  it("Windows 备份目录模式使用 xcopy 并转换斜杠，保留 /Y /K 且不产生双反斜杠", () => {
    const cmd = buildRemoteBackupCopyCommand(
      "Windows",
      "D:/app/Foo.dll",
      "D:/bk/Foo.dll",
      "D:/bk/"
    );
    expect(cmd).toContain('if exist "D:\\app\\Foo.dll"');
    expect(cmd).toContain('xcopy /Y /K "D:\\app\\Foo.dll" "D:\\bk\\"');
    expect(cmd).not.toContain('D:\\bk\\\\');
    expect(cmd).toContain(REMOTE_COPY_MARKERS.skipped);
  });

  it("Windows 单文件模式（winDirDestination=null）使用 copy /Y", () => {
    const cmd = buildRemoteBackupCopyCommand(
      "Windows",
      "D:/bk/Foo.dll",
      "D:/app/Foo.dll",
      null,
      false
    );
    expect(cmd).toContain('if exist "D:\\bk\\Foo.dll"');
    expect(cmd).toContain('copy "D:\\bk\\Foo.dll" "D:\\app\\Foo.dll" /Y');
    expect(cmd).toContain(REMOTE_COPY_MARKERS.copied);
    expect(cmd).toContain(REMOTE_COPY_MARKERS.failed);
    expect(cmd).toContain(REMOTE_COPY_MARKERS.skipped);
  });

  it("解析输出标记：failed 优先，无标记兜底判 failed", () => {
    expect(parseRemoteBackupCopyResult("ok\n__BACKUP_COPIED__\n")).toBe("copied");
    expect(parseRemoteBackupCopyResult("__BACKUP_SKIPPED__\r\n")).toBe("skipped");
    expect(parseRemoteBackupCopyResult("__BACKUP_COPIED__ __BACKUP_FAILED__")).toBe("failed");
    expect(parseRemoteBackupCopyResult("")).toBe("failed");
    expect(parseRemoteBackupCopyResult(null)).toBe("failed");
    expect(parseRemoteBackupCopyResult(undefined)).toBe("failed");
  });

  it("格式化跳过摘要与明细行（兼容空数组和 null/undefined）", () => {
    expect(formatBackupSkipMessage([])).toBe("");
    expect(formatBackupSkipMessage(null)).toBe("");
    expect(formatBackupSkipMessage(undefined)).toBe("");
    expect(formatBackupSkipMessage(["A.dll", "B.dll"])).toBe(
      "跳过 2 个远程不存在的文件：A.dll、B.dll"
    );
    expect(formatSkippedFileLines([], "备份中不存在")).toEqual([]);
    expect(formatSkippedFileLines(undefined, "备份中不存在")).toEqual([]);
    expect(formatSkippedFileLines(["A.dll"], "备份中不存在")).toEqual([
      "跳过 1 个备份中不存在的文件：",
      "　　- A.dll",
    ]);
  });
});
