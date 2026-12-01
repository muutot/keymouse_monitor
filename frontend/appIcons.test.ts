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
    h.setIcons(() => ({ "Code.exe": "data:image/png;base64,REAL" }));
    inv.mockResolvedValueOnce({ "Qoder.exe": "data:image/png;base64,Q" });
    ingestAppIcons(h.setIcons, ["Code.exe", "Qoder.exe"], () => false);
    await tick();
    expect(inv).toHaveBeenCalledTimes(1);
    expect(inv.mock.calls[0][1]).toEqual({ apps: ["Qoder.exe"] });
    expect(h.state["Code.exe"]).toBe("data:image/png;base64,REAL");
    expect(h.state["Qoder.exe"]).toBe("data:image/png;base64,Q");
  });
});
