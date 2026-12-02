import { describe, it, expect, vi, beforeEach } from "vitest";

const { getSettingsMock } = vi.hoisted(() => ({
  getSettingsMock: vi.fn(),
}));

vi.mock("@/database/settings/index", () => ({
  useSettingsDb: () => ({ getSettings: getSettingsMock }),
}));

import {
  defaultSettings,
  loadPublishSettings,
  isIncrementalUploadEnabled,
} from "./publishSettings";

describe("publishSettings uploadIncrementalEnabled", () => {
  beforeEach(() => vi.clearAllMocks());

  it("默认值开启差异上传", () => {
    expect(defaultSettings().uploadIncrementalEnabled).toBe(1);
    expect(isIncrementalUploadEnabled()).toBe(true);
  });

  it("加载为 0 时关闭差异上传，为 1 或空值时开启", async () => {
    getSettingsMock.mockResolvedValueOnce({
      code: 0,
      data: { ...defaultSettings(), uploadIncrementalEnabled: 0 },
    });
    await loadPublishSettings();
    expect(isIncrementalUploadEnabled()).toBe(false);

    getSettingsMock.mockResolvedValueOnce({
      code: 0,
      data: { ...defaultSettings(), uploadIncrementalEnabled: 1 },
    });
    await loadPublishSettings();
    expect(isIncrementalUploadEnabled()).toBe(true);

    getSettingsMock.mockResolvedValueOnce({
      code: 0,
      data: { ...defaultSettings(), uploadIncrementalEnabled: null as unknown as number },
    });
    await loadPublishSettings();
    expect(isIncrementalUploadEnabled()).toBe(true);
  });
});
