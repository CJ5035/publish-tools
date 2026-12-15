import { expect, it, vi } from "vitest";
import { useImportExportDb } from "./index";

const database = vi.hoisted(() => ({ select: vi.fn(), execute: vi.fn() }));
vi.mock("@/database/sqlite", () => ({ db: async () => database }));

it("测试环境模板不能触发发布配置替换", async () => {
  database.execute.mockClear();
  await expect(useImportExportDb().executeImport([{ version: 1, components: [] }]))
    .rejects.toThrow("发布配置格式无效");
  expect(database.execute).not.toHaveBeenCalled();
});

it("按旧 ID 关联乱序服务器，不重复映射或改写目录和开关", async () => {
  database.select.mockResolvedValue([]);
  let nextId = 0;
  database.execute.mockImplementation(async () => ({ lastInsertId: ++nextId }));
  const item = {
    project: { code: "fixture" },
    appconfig: {
      environment: 2,
      configItemsJson: JSON.stringify({
        webClient: { serverIds: [4, 1], serverPath: "out/1/4", serverArr: [{ id: 1 }] },
        wpfClient: { serverId: 4, isCompress: 1 },
      }),
    },
    servers: [{ oldServerId: 1 }, { oldServerId: 4 }],
  };
  const api = useImportExportDb();
  expect((await api.executeImport([item]))[0].success).toBe(true);
  const [, [json]] = database.execute.mock.calls.find(([sql]) => sql.startsWith("UPDATE"));
  expect(JSON.parse(json)).toEqual({
    webClient: { serverIds: [4, 3], serverPath: "out/1/4", serverArr: [{ id: 3 }] },
    wpfClient: { serverId: 4, isCompress: 1 },
  });
});
