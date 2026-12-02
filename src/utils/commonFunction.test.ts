import { describe, it, expect, vi, beforeEach } from "vitest";

const { toClipboardMock, successMock, errorMock } = vi.hoisted(() => ({
  toClipboardMock: vi.fn(),
  successMock: vi.fn(),
  errorMock: vi.fn(),
}));

vi.mock("vue-clipboard3", () => ({
  default: () => ({ toClipboard: toClipboardMock }),
}));
vi.mock("element-plus", () => ({
  ElMessage: { success: successMock, error: errorMock },
}));
vi.mock("vue-i18n", () => ({
  useI18n: () => ({ t: (k: string) => k }),
}));

import commonFunction from "./commonFunction";

describe("commonFunction copyText", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("剪贴板异步失败时不报成功并 reject", async () => {
    toClipboardMock.mockRejectedValueOnce(new Error("clipboard denied"));
    const { copyText } = commonFunction();
    await expect(copyText("hello")).rejects.toThrow("clipboard denied");
    expect(successMock).not.toHaveBeenCalled();
    expect(errorMock).toHaveBeenCalledWith("message.layout.copyTextError");
  });

  it("剪贴板异步成功后提示成功并 resolve", async () => {
    toClipboardMock.mockResolvedValueOnce(undefined);
    const { copyText } = commonFunction();
    await expect(copyText("hello")).resolves.toBe("hello");
    expect(successMock).toHaveBeenCalledWith("message.layout.copyTextSuccess");
  });
});
