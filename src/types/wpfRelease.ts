export type ArchiveRole = "previous" | "candidate";
export type ReleaseStatus = "inProgress" | "success" | "failed" | "needsAttention";
export type PromotionStatus = "success" | "unchanged" | "rolledBack" | "needsAttention";

export interface StagedFile {
  stagedPath: string;
  remotePath: string;
  sha256: string;
  previousSha256: string | null;
  isManifest: boolean;
}

export interface PromotionResult {
  status: PromotionStatus;
  message: string;
  lockPath: string;
  livePaths: string[];
  stagedPaths: string[];
  rollbackPaths: string[];
  failedPaths: string[];
  recoveryPaths: string[];
  warnings: string[];
}

export interface ArchivedFile {
  path: string;
  fileName: string;
  role: ArchiveRole;
  remotePath: string;
  sha256: string;
  size: number;
}

export interface RunInfo {
  runId: string;
  projectName: string;
  environment: number;
  serverId: number;
  remotePath: string;
  archiveDir: string;
  status: ReleaseStatus;
  pinned: boolean;
  files: ArchivedFile[];
  recoveryPaths: string[];
  updatedAt: number;
  finishedAt: number | null;
}

export interface PruneReport {
  removedRuns: string[];
  warnings: string[];
}
