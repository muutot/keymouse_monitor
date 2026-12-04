import { beforeEach, describe, expect, it, vi } from "vitest";

// Make service.ts treat this as the Tauri desktop runtime so getAppIcons
// actually reaches invoke(); the real module is otherwise untouched.
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: () => true,
}));

import { invoke } from "@tauri-apps/api/core";
import { ingestAppIcons } from "./service";

const inv = vi.mocked(invoke);
const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function harness() {
  let state: Record<string, string> = {};
  const setIcons = (
    updater: (prev: Record<string, string>) => Record<string, string>,
  ) => {
    state = updater(state);
  };
  return {
    setIcons,
    get state() {
      return state;
    },
  };
}

describe("ingestAppIcons 缓存重试", () => {
  beforeEach(() => inv.mockReset());

  it('未解析的 "" 占位下次刷新会重试，真图标不再重复请求', async () => {
    const h = harness();

    // First report: Qoder not running -> nothing resolved -> "" placeholder.
    inv.mockResolvedValueOnce({});
    ingestAppIcons(h.setIcons, ["Qoder.exe"], () => false);
    expect(h.state["Qoder.exe"]).toBe("");
    await tick();

    // Next report refresh (focus/visibility/stats-changed): Qoder now running.
    inv.mockResolvedValueOnce({
      "Qoder.exe": "data:image/png;base64,AAA",
    });
    ingestAppIcons(h.setIcons, ["Qoder.exe"], () => false);
    await tick();
    expect(inv).toHaveBeenCalledTimes(2);
    expect(h.state["Qoder.exe"]).toBe("data:image/png;base64,AAA");

    // A resolved data URL must never be re-requested.
    ingestAppIcons(h.setIcons, ["Qoder.exe"], () => false);
    await tick();
    expect(inv).toHaveBeenCalledTimes(2);
  });

  it("只请求缺失项，已有真图标的应用被跳过", async () => {
    const h = harness();
    // Seed through the real flow with names this test owns (the module-level
    // icon cache persists across tests in this file): VSCode resolves on the
    // first report, so the second report must only request Zed.exe.
    inv.mockResolvedValueOnce({ "VSCode.exe": "data:image/png;base64,REAL" });
    ingestAppIcons(h.setIcons, ["VSCode.exe"], () => false);
    await tick();
    inv.mockResolvedValueOnce({ "Zed.exe": "data:image/png;base64,Z" });
    ingestAppIcons(h.setIcons, ["VSCode.exe", "Zed.exe"], () => false);
    await tick();
    expect(inv).toHaveBeenLastCalledWith("get_app_icons", {
      apps: ["Zed.exe"],
    });
    expect(h.state["VSCode.exe"]).toBe("data:image/png;base64,REAL");
    expect(h.state["Zed.exe"]).toBe("data:image/png;base64,Z");
  });
});
