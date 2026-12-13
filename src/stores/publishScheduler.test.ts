import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { usePublishSchedulerStore } from "./publishScheduler";

const f = vi.hoisted(() => ({
  execute: vi.fn(), invoke: vi.fn(), getPendingSchedules: vi.fn(), updateScheduleStatus: vi.fn(),
  getExecutingSchedules: vi.fn(async () => ({ code: 0, data: [] })),
  getPublishAppconfigs: vi.fn(), publish: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: f.invoke }));
vi.mock("@/database/publishSchedule/index", () => ({ usePublishScheduleDb: () => f }));
vi.mock("@/database/sqlite", () => ({ db: async () => f }));
vi.mock("@/database/appconfig/index", () => ({ useAppconfigDb: () => f }));
vi.mock("@/utils/publishSettings", () => ({ loadPublishSettings: async () => {} }));
vi.mock("@tauri-apps/plugin-notification", () => ({ sendNotification: vi.fn() }));
vi.mock("@/composables/usePublishFlow", () => ({
  oneClickPublishing: f.publish, projectPublish: f.publish, resolveAssemblyOutPath: async () => "",
}));
vi.mock("@/composables/publishFlowSupport", () => ({
  createPublishSignal: vi.fn(), createStatusCtl: vi.fn(), createGeneratePublishLogState: vi.fn(),
  createLogStoreForScheduler: () => ({ print: vi.fn(), logs: { value: [] } }),
  buildScheduleMutexKey: String, collectRunLogText: () => "log", cloneAppconfig: vi.fn(),
}));
const row = (id: number, projectId = id) => ({ id, projectId, scheduledTime: "2020-01-01 00:00:00", publishType: "一键发布" });
beforeEach(() => {
  setActivePinia(createPinia());
  vi.useFakeTimers();
  vi.clearAllMocks();
  f.invoke.mockResolvedValue("claimed");
  f.updateScheduleStatus.mockResolvedValue({ code: 0 });
  f.getPublishAppconfigs.mockResolvedValue({ code: 0, data: { data: { id: 1 } } });
  f.publish.mockResolvedValue(true);
});
afterEach(() => vi.useRealTimers());

it("查询后暂停，旧扫描不能认领，重复恢复只扫描一次", async () => {
  let resolve!: (value: unknown) => void;
  f.getPendingSchedules.mockReturnValueOnce(new Promise(done => { resolve = done; }))
    .mockResolvedValue({ code: 0, data: [row(1)] });
  const scheduler = usePublishSchedulerStore();
  scheduler.start();
  await vi.advanceTimersByTimeAsync(0);
  scheduler.pause();
  resolve({ code: 0, data: [row(1)] });
  await vi.advanceTimersByTimeAsync(60000);
  expect(f.publish).not.toHaveBeenCalled();
  scheduler.resume();
  scheduler.resume();
  await vi.advanceTimersByTimeAsync(0);
  expect(f.getPendingSchedules).toHaveBeenCalledTimes(2);
  expect(f.publish).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(1);
  expect(f.getExecutingSchedules).not.toHaveBeenCalled();
});

it("不同项目并行，同项目冲突仅在认领成功后落库", async () => {
  f.getPendingSchedules.mockResolvedValue({ code: 0, data: [row(1), row(2), row(3, 1), row(4, 2)] });
  f.invoke.mockImplementation(async (_, args) => args?.scheduleId === 4 ? "paused" : "claimed");
  const scheduler = usePublishSchedulerStore();
  scheduler.start();
  await vi.advanceTimersByTimeAsync(0);
  expect(f.publish).toHaveBeenCalledTimes(2);
  expect(f.invoke.mock.calls.filter(([name]) => name === "confirm_schedule")).toHaveLength(3);
  expect(f.invoke).toHaveBeenCalledWith("confirm_schedule", {scheduleId: 3, status: "failed", resultLog: expect.stringContaining("冲突")});
});

it("终态写失败只补交原结果", async () => {
  f.invoke.mockResolvedValue("claimed");
  f.getPendingSchedules.mockResolvedValue({ code: 0, data: [row(1)] });
  let first = true;
  f.invoke.mockImplementation(async (name) => {
    if (name === "confirm_schedule" && first) {
      first = false;
      throw new Error("busy");
    }
    return "claimed";
  });
  usePublishSchedulerStore().start();
  await vi.advanceTimersByTimeAsync(5000);
  expect(f.publish).toHaveBeenCalledTimes(1);
  expect(f.updateScheduleStatus).not.toHaveBeenCalled();
  const receipt = ["confirm_schedule", { scheduleId: 1, status: "completed", resultLog: "log" }];
  expect(f.invoke.mock.calls.filter(([name]) => name === "confirm_schedule")).toEqual([receipt, receipt]);
});

it("取消和改期仅更新待执行记录，执行中禁止删除，零行更新报告冲突", async () => {
  const { usePublishScheduleDb } = await vi.importActual<typeof import("@/database/publishSchedule/index")>("@/database/publishSchedule/index");
  const db = usePublishScheduleDb();
  f.execute.mockResolvedValue({ rowsAffected: 0 });
  expect((await db.updateScheduleStatus(7, "cancelled")).code).not.toBe(0);
  expect(f.execute).toHaveBeenCalledWith(expect.stringContaining("WHERE id = $3 AND status = 'pending'"), ["cancelled", expect.any(String), 7]);
  expect((await db.updateScheduleStatus(7, "cancelled", "log")).code).not.toBe(0);
  expect(f.execute).toHaveBeenCalledWith(expect.stringContaining("WHERE id = $4 AND status = 'pending'"), ["cancelled", expect.any(String), "log", 7]);
  expect((await db.updateScheduleTime(7, "2028-01-01")).code).not.toBe(0);
  expect(f.execute).toHaveBeenCalledWith(expect.stringContaining("WHERE id = $2 AND status = 'pending'"), ["2028-01-01", 7]);
  expect((await db.deleteSchedule(7)).code).not.toBe(0);
  expect(f.execute).toHaveBeenCalledWith(expect.stringContaining("status <> 'executing'"), [7]);
  expect(f.execute).toHaveBeenCalledWith(expect.stringContaining("owner_state <> 'ReleasedConfirmed'"), [7]);
});

it("Running 事件先于初始化时共享一次就绪通知", async () => {
  const scheduler = usePublishSchedulerStore();
  f.getPendingSchedules.mockResolvedValue({code: 0, data: [row(1)]});
  scheduler.resume();
  await Promise.all([scheduler.initialize(), scheduler.initialize()]);
  await vi.advanceTimersByTimeAsync(0);
  expect(f.invoke.mock.calls.filter(([name]) => name === "scheduler_ready")).toHaveLength(1);
  expect(f.publish).toHaveBeenCalledTimes(1);
});
