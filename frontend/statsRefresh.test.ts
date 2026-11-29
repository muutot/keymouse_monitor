import { afterEach, describe, expect, it, vi } from "vitest";
import { createStatsRefresh } from "./statsRefresh";
afterEach(() => vi.useRealTimers());
describe("实时统计刷新", () => {
  it("连续输入仍按固定窗口刷新，不等待停止输入", () => {
    vi.useFakeTimers();
    const refresh = vi.fn();
    const scheduler = createStatsRefresh(refresh);
    for (let i = 0; i < 6; i++) {
      scheduler.schedule();
      vi.advanceTimersByTime(600);
    }
    expect(refresh).toHaveBeenCalledTimes(3);
  });
  it("单次输入只刷新一次", () => {
    vi.useFakeTimers();
    const refresh = vi.fn();
    createStatsRefresh(refresh).schedule();
    vi.advanceTimersByTime(5000);
    expect(refresh).toHaveBeenCalledTimes(1);
  });
  it("卸载时取消刷新且可重新安排", () => {
    vi.useFakeTimers();
    const refresh = vi.fn();
    const scheduler = createStatsRefresh(refresh);
    scheduler.schedule();
    scheduler.cancel();
    vi.advanceTimersByTime(5000);
    expect(refresh).not.toHaveBeenCalled();
    scheduler.schedule();
    vi.advanceTimersByTime(1200);
    expect(refresh).toHaveBeenCalledTimes(1);
  });
});
