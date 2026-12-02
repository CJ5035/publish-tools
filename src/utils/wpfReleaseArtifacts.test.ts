import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  cmdInvoke: vi.fn(),
  uploadServerFilesWithRetry: vi.fn(),
}));

vi.mock("@/utils/command", () => ({ cmdInvoke: mocks.cmdInvoke }));
vi.mock("@/utils/other", () => ({ removeSlash: (value: string) => value }));
vi.mock("@/composables/useDeployTask", () => ({ useDeployTask: () => ({ genRunId: () => "test-run" }) }));
vi.mock("@/utils/uploadServerFilesWithRetry", () => ({
  uploadServerFilesWithRetry: mocks.uploadServerFilesWithRetry,
}));

import { commitWpfRelease } from "./wpfReleaseArtifacts";

const makeRunInfo = () => ({
  runId: "wpf_test_run",
  projectName: "TestProject",
  environment: 1,
  serverId: 17,
  remotePath: "/srv/wpf",
  archiveDir: "D:/out/release-archive/WpfClient/17/wpf_test_run",
  status: "inProgress",
  pinned: false,
  files: [
    {
      path: "D:/out/release-archive/WpfClient/17/wpf_test_run/previous/Plugins.zip",
      fileName: "Plugins.zip",
      role: "previous",
      remotePath: "/srv/wpf/Plugins.zip",
      sha256: "oldziphash",
      size: 20,
    },
    {
      path: "D:/out/release-archive/WpfClient/17/wpf_test_run/previous/Manifest.xml",
      fileName: "Manifest.xml",
      role: "previous",
      remotePath: "/srv/wpf/Manifest.xml",
      sha256: "oldmanifesthash",
      size: 10,
    },
    {
      path: "D:/out/release-archive/WpfClient/17/wpf_test_run/candidate/Plugins.zip",
      fileName: "Plugins.zip",
      role: "candidate",
      remotePath: "/srv/wpf/Plugins.zip",
      sha256: "newziphash",
      size: 21,
    },
    {
      path: "D:/out/release-archive/WpfClient/17/wpf_test_run/candidate/Manifest.xml",
      fileName: "Manifest.xml",
      role: "candidate",
      remotePath: "/srv/wpf/Manifest.xml",
      sha256: "newmanifesthash",
      size: 11,
    },
  ],
  recoveryPaths: [],
  updatedAt: 1,
  finishedAt: null,
});

const makeContext = (overrides: Record<string, unknown> = {}) => {
  const logger = { print: vi.fn(), clear: vi.fn(), logs: { value: [] } };
  return {
    projectId: 1,
    projectName: "TestProject",
    environment: 1,
    isScheduled: true,
    appconfig: {} as any,
    assemblyOutPath: "D:/out/TestProject/Dev",
    logger,
    signal: { stopped: false, paused: false, resumeResolve: null },
    status: {} as any,
    generatePublishLog: {} as any,
    deployRecorder: null,
    ...overrides,
  } as any;
};

const promotionSuccess = {
  status: "success",
  message: "WpfClient files promoted",
  lockPath: "/srv/wpf/.wpf-release.lock",
  livePaths: ["/srv/wpf/Plugins.zip", "/srv/wpf/Manifest.xml"],
  stagedPaths: [],
  rollbackPaths: [],
  failedPaths: [],
  recoveryPaths: [],
  warnings: [],
};

beforeEach(() => {
  vi.clearAllMocks();
  mocks.uploadServerFilesWithRetry.mockResolvedValue({ code: 0, data: "ok" });
});

describe("commitWpfRelease scheduled reporting", () => {
  it("logs archive target and final status without credentials, and updates the page callback", async () => {
    const runInfo = makeRunInfo();
    const finished = vi.fn();
    const ctx = makeContext({ onWpfArchiveReady: finished });
    mocks.cmdInvoke.mockImplementation(async (command: string, args: any) => {
      if (command === "wpf_list_archive_runs") return { code: 0, data: [runInfo] };
      if (command === "wpf_finish_archive_run") {
        return { code: 0, data: { ...runInfo, status: args.status, recoveryPaths: args.recoveryPaths ?? [], finishedAt: 2 } };
      }
      if (command === "wpf_verify_promote") return { code: 0, data: promotionSuccess };
      if (command === "wpf_prune_archive") return { code: 0, data: { removedRuns: [], warnings: [] } };
      throw new Error(`unexpected command: ${command}`);
    });

    const result = await commitWpfRelease(ctx, runInfo as any, {
      server: "test-host:22",
      username: "test-user",
      password: "do-not-log-this-password",
    });

    expect(result.status).toBe("success");
    expect(finished).toHaveBeenLastCalledWith(expect.objectContaining({ status: "success", remotePath: "/srv/wpf" }));
    const logText = ctx.logger.print.mock.calls.map((call: unknown[]) => String(call[0])).join("\n");
    expect(logText).toContain("D:/out/release-archive/WpfClient");
    expect(logText).toContain("/srv/wpf");
    expect(logText).toContain("状态=success");
    expect(logText).not.toContain("do-not-log-this-password");
    expect(logText).not.toContain("test-user");
  });

  it("logs staged upload failure as unchanged and never reports it as success", async () => {
    const runInfo = makeRunInfo();
    const ctx = makeContext();
    mocks.cmdInvoke.mockImplementation(async (command: string, args: any) => {
      if (command === "wpf_list_archive_runs") return { code: 0, data: [runInfo] };
      if (command === "wpf_finish_archive_run") {
        return { code: 0, data: { ...runInfo, status: args.status, recoveryPaths: args.recoveryPaths ?? [], finishedAt: 2 } };
      }
      throw new Error(`unexpected command: ${command}`);
    });
    mocks.uploadServerFilesWithRetry.mockResolvedValue({
      code: 1,
      data: "network interrupted for test-user with do-not-log-this-password",
    });

    const result = await commitWpfRelease(ctx, runInfo as any, {
      server: "test-host:22",
      username: "test-user",
      password: "do-not-log-this-password",
    });

    expect(result.status).toBe("unchanged");
    const logText = ctx.logger.print.mock.calls.map((call: unknown[]) => String(call[0])).join("\n");
    expect(logText).toContain("状态=unchanged");
    expect(logText).toContain("network interrupted");
    expect(logText).not.toContain("状态=success");
    expect(logText).not.toContain("do-not-log-this-password");
    expect(logText).not.toContain("test-user");
    expect(result.message).not.toContain("do-not-log-this-password");
    expect(result.message).not.toContain("test-user");
  });
});
