import { describe, it, expect, vi, beforeEach } from "vitest";

const { loadMock } = vi.hoisted(() => ({
  loadMock: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-sql", () => ({
  default: {
    load: loadMock,
  },
}));

import { db, closeDb } from "./sqlite";

interface FakeDbOptions {
  /** 各表初始列名（模拟老库已有列，不含新加列） */
  initialColumns?: Partial<Record<string, string[]>>;
  /** 在指定 SQL 匹配时抛出错误（仅触发一次） */
  failOnceOnSql?: RegExp;
}

/**
 * 内存 Fake SQLite 适配器（仅模拟 PRAGMA table_info 与 ALTER TABLE ADD COLUMN）：
 * - 每次 execute/select 经 setTimeout(0) 模拟 Tauri IPC 异步让出，稳定暴露并发 TOCTOU 竞态
 * - 对 ALTER TABLE ADD COLUMN 按 SQLite 语义执行重名校验，重复即抛 code: 1 duplicate column name
 */
function createFakeDatabase(options: FakeDbOptions = {}) {
  const columns = new Map<string, string[]>([
    ["t_app_config", [...(options.initialColumns?.t_app_config ?? ["id", "build_mode"])]],
    ["t_server", [...(options.initialColumns?.t_server ?? ["id", "env_tags"])]],
    ["t_deploy_task", [...(options.initialColumns?.t_deploy_task ?? ["id", "project_id"])]],
    [
      "t_settings",
      [
        ...(options.initialColumns?.t_settings ?? [
          "id",
          "win_service_retry_count",
          "win_service_retry_interval",
          "win_upload_retry_count",
          "win_upload_retry_interval",
          "ms_build_path",
          "upload_incremental_enabled",
        ]),
      ],
    ],
  ]);

  const executedSqls: string[] = [];
  let failedOnce = false;
  const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

  return {
    executedSqls,
    select: vi.fn(async (sql: string) => {
      await tick();
      const pragmaMatch = sql.match(/^PRAGMA\s+table_info\((\w+)\)/i);
      if (pragmaMatch) {
        const table = pragmaMatch[1];
        return (columns.get(table) ?? []).map((name) => ({ name }));
      }
      return [];
    }),
    execute: vi.fn(async (sql: string) => {
      await tick();
      executedSqls.push(sql);

      if (options.failOnceOnSql && !failedOnce && options.failOnceOnSql.test(sql)) {
        failedOnce = true;
        throw "error returned from database: (code: 5) database is locked";
      }

      const addColMatch = sql.match(
        /^ALTER\s+TABLE\s+(\w+)\s+ADD\s+COLUMN\s+(\w+)\b/i
      );
      if (addColMatch) {
        const [, table, col] = addColMatch;
        const list = columns.get(table) ?? [];
        if (list.some((existing) => existing.toLowerCase() === col.toLowerCase())) {
          throw `error returned from database: (code: 1) duplicate column name: ${col}`;
        }
        list.push(col);
        columns.set(table, list);
      }

      return { rowsAffected: 0, lastInsertId: 0 };
    }),
    close: vi.fn(async () => {
      await tick();
      return true;
    }),
  };
}

describe("sqlite db() single-flight initialization", () => {
  beforeEach(async () => {
    await closeDb();
    vi.resetAllMocks();
  });

  it("4 路启动并发调用 db() 时仅加载和迁移一次，不触发 duplicate column name: backup_id", async () => {
    const fakeDb = createFakeDatabase({
      // 模拟老库：t_deploy_task 尚无 backup_id 列
      initialColumns: { t_deploy_task: ["id", "project_id", "status"] },
    });
    loadMock.mockImplementation(async () => {
      await new Promise<void>((resolve) => setTimeout(resolve, 0));
      return fakeDb;
    });

    // 使用 allSettled 等待全部 4 路落定，避免早退导致残留异步任务污染后续用例
    const results = await Promise.allSettled([db(), db(), db(), db()]);
    const rejected = results.filter(
      (r): r is PromiseRejectedResult => r.status === "rejected"
    );
    expect(rejected).toEqual([]);

    const instances = results.map(
      (r) => (r as PromiseFulfilledResult<unknown>).value
    );
    expect(instances).toEqual([fakeDb, fakeDb, fakeDb, fakeDb]);
    expect(loadMock).toHaveBeenCalledTimes(1);

    const alterBackupCalls = fakeDb.executedSqls.filter((sql) =>
      sql.includes("ALTER TABLE t_deploy_task ADD COLUMN backup_id")
    );
    expect(alterBackupCalls).toHaveLength(1);
  });

  it("首次初始化失败时不毒化缓存，后续调用 db() 可重新成功初始化", async () => {
    const fakeDb = createFakeDatabase({
      failOnceOnSql: /ALTER TABLE t_deploy_task ADD COLUMN backup_id/,
    });
    loadMock.mockResolvedValue(fakeDb);

    // 首次并发调用共享同一次失败，不应部分成功
    const results = await Promise.allSettled([db(), db()]);
    expect(results.every((r) => r.status === "rejected")).toBe(true);

    // 失败后缓存已清空，重试时重新加载并成功完成迁移
    const recovered = await db();
    expect(recovered).toBe(fakeDb);
    expect(loadMock).toHaveBeenCalledTimes(2);
  });

  it("初始化期间调用 closeDb() 会等待在途初始化落地并关闭连接，后续 db() 重新加载新实例", async () => {
    let releaseFirstLoad!: (value: ReturnType<typeof createFakeDatabase>) => void;
    const firstDb = createFakeDatabase();
    const secondDb = createFakeDatabase();

    loadMock
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            releaseFirstLoad = resolve;
          })
      )
      .mockResolvedValueOnce(secondDb);

    const pendingFirst = db();
    const closing = closeDb();

    releaseFirstLoad(firstDb);
    await Promise.all([pendingFirst, closing]);
    expect(firstDb.close).toHaveBeenCalledTimes(1);

    const active = await db();
    expect(active).toBe(secondDb);
    expect(loadMock).toHaveBeenCalledTimes(2);
  });
});
